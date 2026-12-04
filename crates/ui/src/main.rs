// The launcher starts ui.exe via ShellExecuteEx for UIAccess, so release builds must not open a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cmp::max;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use azookey_server::TonicNamedPipeServer;
use ipc::{WindowAction, WindowController, WindowService};
use shared::proto::window_service_server::WindowServiceServer;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::platform::windows::{EventLoopBuilderExtWindows, WindowExtWindows};
use tao::{
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
};
use tokio::sync::{mpsc, Mutex};
use tokio::task::JoinHandle;
use tonic::transport::Server;
use uiaccess::check_for_ui_access;
use utils::{get_candidate_window_position, work_area};
use windows::Win32::UI::WindowsAndMessaging::{
    SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE},
};

pub mod candidate;
pub mod indicator;
pub mod ipc;
pub mod uiaccess;
pub mod utils;

#[derive(Debug)]
pub enum UserEvent {
    UpdateHeight(i32),
    UpdateSize(f64, f64),
    UpdateCandidates(String),
    UpdateTree(String),
    UpdateSelection(i32),
    UpdateInputMethod(String),
    WindowAction(WindowAction),
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Without UIAccess the candidate window still works, but stays behind elevated windows.
    match check_for_ui_access() {
        Ok(true) => log_stdout(format_args!("UIAccess is enabled")),
        Ok(false) => log_stdout(format_args!("UIAccess is not enabled")),
        Err(error) => log_stdout(format_args!("Failed to query UIAccess: {error}")),
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event()
        .with_any_thread(true)
        .build();

    // initialize window controller
    let (tx, mut rx) = mpsc::channel(32);
    let window_controller = WindowController::new(tx.clone());
    let grpc_service = WindowService {
        controller: window_controller.clone(),
        candidate_request: tokio::sync::Mutex::default(),
    };

    // start grpc server
    tokio::spawn(async move {
        log_stdout(format_args!("WindowServer listening"));
        Server::builder()
            .add_service(WindowServiceServer::new(grpc_service))
            .serve_with_incoming(TonicNamedPipeServer::new("azookey_ui"))
            .await
            .expect("gRPC server failed");
    });

    let event_loop_proxy = event_loop.create_proxy();
    let task_guard: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::new(Mutex::new(None));

    // Program Files is not writable by standard users (including UIAccess), so keep WebView2
    // user data under the user's LocalAppData instead of beside ui.exe.
    let webview_dir = webview_data_directory();
    std::fs::create_dir_all(&webview_dir).with_context(|| {
        format!(
            "Failed to create WebView2 data dir: {}",
            webview_dir.display()
        )
    })?;
    let mut web_context = wry::WebContext::new(Some(webview_dir));

    let proxy_clone = event_loop_proxy.clone();
    let candidate_window = candidate::create_candidate_window(&event_loop)?;
    let candidate_webview_builder = candidate::create_candidate_webview(&mut web_context)?;
    let candidate_webview = candidate_webview_builder
        .with_devtools(true)
        .with_ipc_handler(move |message| {
            if let Ok(message) = serde_json::from_str::<serde_json::Value>(message.body()) {
                if let Some(type_value) = message.get("type") {
                    // The tree reports its measured size; the list only its fixed height.
                    if type_value == "resize" {
                        if let (Some(width), Some(height)) = (
                            message.get("width").and_then(|width| width.as_f64()),
                            message.get("height").and_then(|height| height.as_f64()),
                        ) {
                            proxy_clone
                                .send_event(UserEvent::UpdateSize(width, height))
                                .unwrap();
                        } else if let Some(height) = message.get("height") {
                            let height = height.as_f64().unwrap_or(0.0);
                            proxy_clone
                                .send_event(UserEvent::UpdateHeight(height as i32))
                                .unwrap();
                        }
                    }
                }
            }
        })
        .build(&candidate_window)?;

    let indicator_window = indicator::create_indicator_window(&event_loop)?;
    let indicator_webview =
        indicator::create_indicator_webview(&indicator_window, &mut web_context)?;

    // handle window actions
    let proxy_clone = event_loop_proxy.clone();
    tokio::spawn(async move {
        while let Some(action) = rx.recv().await {
            match action {
                WindowAction::Show => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::Show))
                        .unwrap();
                }
                WindowAction::Hide => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::Hide))
                        .unwrap();
                }
                WindowAction::SetPosition {
                    top,
                    left,
                    bottom,
                    right,
                } => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::SetPosition {
                            top,
                            left,
                            bottom,
                            right,
                        }))
                        .unwrap();
                }
                WindowAction::SetCandidate { candidates, tree } => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::SetCandidate {
                            candidates,
                            tree,
                        }))
                        .unwrap();
                }
                WindowAction::SetSelection { index } => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::SetSelection {
                            index,
                        }))
                        .unwrap();
                }
                WindowAction::SetInputMode(input_method) => {
                    proxy_clone
                        .send_event(UserEvent::WindowAction(WindowAction::SetInputMode(
                            input_method,
                        )))
                        .unwrap();
                }
            }
        }
    });

    let mut composition_visible = false;
    let mut has_candidates = false;
    // The page is built with the current theme already applied.
    let mut candidate_css = candidate::theme_css();
    // The tree sizes the window to its content; the list keeps the height it measured at load.
    let mut tree_mode = false;
    let mut list_height = 0;
    let mut last_position: Option<(i32, i32, i32, i32)> = None;
    event_loop.run(move |event, _, control_flow| {
        let _web_context = &web_context;
        *control_flow = ControlFlow::Wait;

        let indicator_hwnd = indicator_window.hwnd();

        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(script) => match script {
                event @ (UserEvent::UpdateCandidates(_) | UserEvent::UpdateTree(_)) => {
                    let (function, candidates) = match event {
                        UserEvent::UpdateTree(state) => ("updateTree", state),
                        UserEvent::UpdateCandidates(candidates) => ("updateCandidates", candidates),
                        _ => unreachable!(),
                    };
                    // Replacing the stylesheet forces a full style recalculation; do it only on change.
                    let css = candidate::theme_css();
                    if css != candidate_css {
                        let script =
                            format!("updateTheme({})", serde_json::to_string(&css).unwrap());
                        candidate_webview.evaluate_script(&script).unwrap();
                        candidate_css = css;
                    }
                    candidate_webview
                        .evaluate_script(&format!("{function}({candidates})"))
                        .unwrap();
                }
                UserEvent::UpdateSize(width, height) => {
                    if !tree_mode {
                        return;
                    }
                    candidate_window.set_inner_size(LogicalSize::new(width, height));
                    // Growing may push the window past the screen edge; place it again.
                    if let Some((top, left, bottom, right)) = last_position {
                        let (x, y) = get_candidate_window_position(
                            top,
                            left,
                            bottom,
                            right,
                            &candidate_window,
                        );
                        candidate_window.set_outer_position(PhysicalPosition::new(x, y));
                    }
                }
                UserEvent::UpdateSelection(index) => {
                    candidate_webview
                        .evaluate_script(&format!("updateSelection({})", index))
                        .unwrap();
                }
                UserEvent::UpdateInputMethod(input_method) => {
                    let css = serde_json::to_string(&candidate::theme_css()).unwrap();
                    indicator_webview
                        .evaluate_script(&format!("updateTheme({css})"))
                        .unwrap();
                    indicator_webview
                        .evaluate_script(&format!("updateInputMethod(\"{}\")", input_method))
                        .unwrap();
                }
                UserEvent::UpdateHeight(height) => {
                    let width = candidate_window.inner_size().width as i32;
                    candidate_window.set_inner_size(LogicalSize::new(width, height));
                }
                UserEvent::WindowAction(action) => {
                    match action {
                        WindowAction::Show => {
                            composition_visible = true;
                            // if mode indicator is already shown, hide it
                            let mut task_guard = match task_guard.try_lock() {
                                Ok(guard) => guard,
                                Err(_) => {
                                    log_stderr(format_args!(
                                        "Warning: Failed to lock task_guard, skipping cleanup"
                                    ));
                                    return;
                                }
                            };
                            if let Some(task) = task_guard.take() {
                                task.abort();
                                let _ = unsafe {
                                    ShowWindow(
                                        HWND(indicator_hwnd as *mut std::ffi::c_void),
                                        SW_HIDE,
                                    )
                                };
                            }

                            let _ = unsafe {
                                ShowWindow(
                                    HWND(candidate_window.hwnd() as *mut std::ffi::c_void),
                                    if has_candidates {
                                        SW_SHOWNOACTIVATE
                                    } else {
                                        SW_HIDE
                                    },
                                )
                            };
                        }
                        WindowAction::Hide => {
                            composition_visible = false;
                            let _ = unsafe {
                                ShowWindow(
                                    HWND(candidate_window.hwnd() as *mut std::ffi::c_void),
                                    SW_HIDE,
                                )
                            };
                        }
                        WindowAction::SetPosition {
                            top,
                            left,
                            bottom,
                            right,
                        } => {
                            last_position = Some((top, left, bottom, right));
                            let (x, y) = get_candidate_window_position(
                                top,
                                left,
                                bottom,
                                right,
                                &candidate_window,
                            );

                            unsafe {
                                let _ = SetWindowPos(
                                    HWND(candidate_window.hwnd() as *mut std::ffi::c_void),
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );

                                let _ = SetWindowPos(
                                    HWND(indicator_hwnd as *mut std::ffi::c_void),
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                            candidate_window.set_outer_position(PhysicalPosition::new(x, y));
                            indicator_window.set_outer_position(PhysicalPosition::new(
                                (left - 45) as f64,
                                bottom as f64,
                            ));
                        }
                        WindowAction::SetCandidate { candidates, tree } => {
                            let appearance = shared::AppConfig::read_cached().appearance;
                            let tree = tree.filter(|state| {
                                appearance.is_tree() && !state.tree.clauses.is_empty()
                            });
                            // Every keystroke clears pending predictions; an empty list stays empty.
                            if candidates.is_empty() && tree.is_none() && !has_candidates {
                                return;
                            }
                            has_candidates = !candidates.is_empty() || tree.is_some();
                            unsafe {
                                let _ = ShowWindow(
                                    HWND(candidate_window.hwnd() as *mut std::ffi::c_void),
                                    if composition_visible && has_candidates {
                                        SW_SHOWNOACTIVATE
                                    } else {
                                        SW_HIDE
                                    },
                                );
                            }
                            if let Some(tree) = tree {
                                if !tree_mode {
                                    list_height = candidate_window.inner_size().height;
                                    tree_mode = true;
                                }
                                // Long sentences scroll inside the work area instead of leaving it.
                                let max_width = last_position
                                    .map(|(top, left, bottom, right)| {
                                        let work = work_area(top, left, bottom, right);
                                        (work.right - work.left) as f64
                                            / candidate_window.scale_factor()
                                            - 24.0
                                    })
                                    .unwrap_or(0.0);
                                let state = serde_json::json!({
                                    "tree": tree.tree,
                                    "activeClause": tree.active_clause,
                                    "activeBranch": tree.active_branch,
                                    "items": candidates,
                                    "background": appearance.tree_background_style,
                                    "maxWidth": max_width,
                                });
                                event_loop_proxy
                                    .send_event(UserEvent::UpdateTree(state.to_string()))
                                    .unwrap();
                                return;
                            }
                            let max_len = candidates
                                .iter()
                                .map(|candidate| {
                                    candidate.text.chars().count()
                                        + candidate.subtext.chars().count().min(12)
                                })
                                .max()
                                .unwrap_or(0) as u32;

                            let height = if std::mem::take(&mut tree_mode) {
                                list_height
                            } else {
                                candidate_window.inner_size().height
                            };
                            candidate_window.set_inner_size(PhysicalSize::new(
                                max(225, 120 + max_len * 18),
                                height,
                            ));

                            let candidates = serde_json::to_string(&candidates)
                                .context("Failed to serialize candidates")
                                .unwrap();

                            event_loop_proxy
                                .send_event(UserEvent::UpdateCandidates(candidates))
                                .unwrap();
                        }
                        WindowAction::SetSelection { index } => {
                            event_loop_proxy
                                .send_event(UserEvent::UpdateSelection(index))
                                .unwrap();
                        }
                        WindowAction::SetInputMode(input_method) => {
                            event_loop_proxy
                                .send_event(UserEvent::UpdateInputMethod(input_method))
                                .unwrap();

                            let task_guard = task_guard.try_lock();

                            if let Ok(mut task_guard) = task_guard {
                                if let Some(task) = task_guard.take() {
                                    task.abort();
                                }

                                *task_guard = Some(tokio::spawn(async move {
                                    let _ = unsafe {
                                        ShowWindow(
                                            HWND(indicator_hwnd as *mut std::ffi::c_void),
                                            SW_SHOWNOACTIVATE,
                                        )
                                    };
                                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                                    let _ = unsafe {
                                        ShowWindow(
                                            HWND(indicator_hwnd as *mut std::ffi::c_void),
                                            SW_HIDE,
                                        )
                                    };
                                }));
                            }
                        }
                    }
                }
            },
            _ => (),
        }
    });
}

/// Ignore broken/detached stdio handles so GUI builds never panic on diagnostic logs.
fn log_stdout(args: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stdout(), "{args}");
}

fn log_stderr(args: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stderr(), "{args}");
}

fn webview_data_directory_from(
    local_app_data: Option<PathBuf>,
    roaming_app_data: Option<PathBuf>,
    temp_dir: PathBuf,
) -> PathBuf {
    local_app_data
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| roaming_app_data.filter(|path| !path.as_os_str().is_empty()))
        .unwrap_or(temp_dir)
        .join("Azookey")
        .join("WebView2")
}

fn webview_data_directory() -> PathBuf {
    webview_data_directory_from(
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::var_os("APPDATA").map(PathBuf::from),
        std::env::temp_dir(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_data_directory_prefers_local_app_data_with_writable_fallbacks() {
        assert_eq!(
            webview_data_directory_from(
                Some(PathBuf::from(r"C:\Users\Test\AppData\Local")),
                Some(PathBuf::from(r"C:\Users\Test\AppData\Roaming")),
                PathBuf::from(r"C:\Temp"),
            ),
            PathBuf::from(r"C:\Users\Test\AppData\Local\Azookey\WebView2")
        );
        assert_eq!(
            webview_data_directory_from(
                Some(PathBuf::new()),
                Some(PathBuf::from(r"C:\Users\Test\AppData\Roaming")),
                PathBuf::from(r"C:\Temp"),
            ),
            PathBuf::from(r"C:\Users\Test\AppData\Roaming\Azookey\WebView2")
        );
        assert_eq!(
            webview_data_directory_from(None, None, PathBuf::from(r"C:\Temp")),
            PathBuf::from(r"C:\Temp\Azookey\WebView2")
        );
    }
}
