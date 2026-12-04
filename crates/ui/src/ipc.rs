use shared::proto::{
    window_service_server::WindowService as WindowServiceProto, ConversionTree, EmptyResponse,
    SetCandidateRequest, SetInputModeRequest, SetPositionRequest, SetSelectionRequest,
};
use tokio::sync::mpsc;
use tonic::{Request, Response, Status};

pub async fn update_server_config() -> anyhow::Result<()> {
    let channel = tonic::transport::Endpoint::try_from("http://localhost")?
        .connect_with_connector(tower::service_fn(|_| async {
            tokio::net::windows::named_pipe::ClientOptions::new()
                .open(shared::pipe_path("azookey_server"))
                .and_then(|client| {
                    use std::os::windows::io::AsRawHandle as _;
                    shared::verify_pipe_server(client.as_raw_handle())?;
                    Ok(hyper_util::rt::TokioIo::new(client))
                })
        }))
        .await?;
    shared::proto::azookey_service_client::AzookeyServiceClient::new(channel)
        .update_config(shared::proto::UpdateConfigRequest {})
        .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct WindowController {
    sender: mpsc::Sender<WindowAction>,
}

impl WindowController {
    pub fn new(sender: mpsc::Sender<WindowAction>) -> Self {
        Self { sender }
    }

    /// Forward an RPC action to the window loop and report a closed loop as unavailable.
    #[allow(
        clippy::result_large_err,
        reason = "Preserve tonic's RPC error type at the service boundary"
    )]
    async fn send(&self, action: WindowAction) -> Result<(), Status> {
        self.sender
            .send(action)
            .await
            .map_err(|_| Status::unavailable("window event loop is closed"))
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CandidateView {
    pub text: String,
    pub subtext: String,
}

/// The tree the window shows and what it highlights.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TreeState {
    pub tree: ConversionTree,
    /// The clause being converted; -1 for the whole conversion.
    pub active_clause: i32,
    /// The selected candidate; None while typing.
    pub active_branch: Option<i32>,
}

/// The request whose candidates may still be replaced, and the tree it shows.
#[derive(Debug, Default)]
pub struct ShownCandidates {
    request_id: String,
    tree: Option<TreeState>,
}

// ウィンドウ操作コマンド
#[derive(Debug, serde::Serialize)]
pub enum WindowAction {
    Show,
    Hide,
    SetPosition {
        top: i32,
        left: i32,
        bottom: i32,
        right: i32,
    },
    SetSelection {
        index: i32,
    },
    SetCandidate {
        candidates: Vec<CandidateView>,
        tree: Option<TreeState>,
    },
    SetInputMode(String),
}

#[derive(Debug)]
pub struct WindowService {
    pub controller: WindowController,
    pub candidate_request: tokio::sync::Mutex<ShownCandidates>,
}

#[tonic::async_trait]
impl WindowServiceProto for WindowService {
    async fn show_window(
        &self,
        _request: Request<EmptyResponse>,
    ) -> Result<Response<EmptyResponse>, Status> {
        self.controller.send(WindowAction::Show).await?;
        Ok(Response::new(EmptyResponse {}))
    }

    async fn hide_window(
        &self,
        _request: Request<EmptyResponse>,
    ) -> Result<Response<EmptyResponse>, Status> {
        self.controller.send(WindowAction::Hide).await?;
        Ok(Response::new(EmptyResponse {}))
    }
    async fn set_window_position(
        &self,
        request: Request<SetPositionRequest>,
    ) -> Result<Response<EmptyResponse>, Status> {
        let position = request
            .into_inner()
            .position
            .ok_or_else(|| Status::invalid_argument("position is required"))?;
        let top = position.top;
        let left = position.left;
        let bottom = position.bottom;
        let right = position.right;
        self.controller
            .send(WindowAction::SetPosition {
                top,
                left,
                bottom,
                right,
            })
            .await?;

        Ok(Response::new(EmptyResponse {}))
    }

    async fn set_candidate(
        &self,
        request: Request<SetCandidateRequest>,
    ) -> Result<Response<EmptyResponse>, Status> {
        let request = request.into_inner();
        // Serialize activation and delivery so an older prediction cannot overwrite new input.
        let mut shown = self.candidate_request.lock().await;
        if request.activate {
            shown.request_id = request.request_id.clone();
            shown.tree = None;
        } else if shown.request_id != request.request_id {
            return Ok(Response::new(EmptyResponse {}));
        }
        let tree = match request.tree {
            Some(tree) => Some(TreeState {
                tree,
                active_clause: request.active_clause_index.unwrap_or(-1),
                active_branch: request.active_branch_index,
            }),
            // Predictions that arrive later join the tree shown for the same input as its banner.
            None if !request.activate => shown.tree.clone().map(|mut state| {
                state.tree.predictions = if request.candidate_items.is_empty() {
                    request.candidates.clone()
                } else {
                    request
                        .candidate_items
                        .iter()
                        .map(|item| item.text.clone())
                        .collect()
                };
                state
            }),
            None => None,
        };
        shown.tree.clone_from(&tree);
        let candidates = if request.candidate_items.is_empty() {
            request
                .candidates
                .into_iter()
                .map(|text| CandidateView {
                    text,
                    subtext: String::new(),
                })
                .collect()
        } else {
            request
                .candidate_items
                .into_iter()
                .map(|candidate| CandidateView {
                    text: candidate.text,
                    subtext: candidate.subtext,
                })
                .collect()
        };

        self.controller
            .send(WindowAction::SetCandidate { candidates, tree })
            .await?;

        Ok(Response::new(EmptyResponse {}))
    }

    async fn set_selection(
        &self,
        request: Request<SetSelectionRequest>,
    ) -> Result<Response<EmptyResponse>, Status> {
        let index = request.into_inner().index;
        self.controller
            .send(WindowAction::SetSelection { index })
            .await?;

        Ok(Response::new(EmptyResponse {}))
    }

    async fn set_input_mode(
        &self,
        request: Request<SetInputModeRequest>,
    ) -> Result<Response<EmptyResponse>, Status> {
        let mode = request.into_inner().mode;
        self.controller
            .send(WindowAction::SetInputMode(mode))
            .await?;

        Ok(Response::new(EmptyResponse {}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stale_predictions_cannot_replace_new_input_or_conversion() {
        let (sender, mut receiver) = mpsc::channel(8);
        let service = WindowService {
            controller: WindowController::new(sender),
            candidate_request: tokio::sync::Mutex::default(),
        };
        for (id, activate, text) in [
            ("old", true, ""),
            ("new", true, ""),
            ("old", false, "古い予測"),
            ("new", false, "新しい予測"),
            ("space", true, "通常変換"),
            ("new", false, "遅れた予測"),
        ] {
            service
                .set_candidate(Request::new(SetCandidateRequest {
                    candidates: vec![text.into()],
                    candidate_items: vec![],
                    request_id: id.into(),
                    activate,
                    ..Default::default()
                }))
                .await
                .unwrap();
        }
        let mut displayed = Vec::new();
        while let Ok(WindowAction::SetCandidate { candidates, .. }) = receiver.try_recv() {
            displayed.push(candidates[0].text.clone());
        }
        assert_eq!(displayed, ["", "", "新しい予測", "通常変換"]);
    }

    fn tree(text: &str) -> ConversionTree {
        ConversionTree {
            clauses: vec![shared::proto::TreeClauseNode {
                text: text.into(),
                corresponding_count: 3,
                probability: 90,
                ..Default::default()
            }],
            predictions: vec![],
        }
    }

    #[tokio::test]
    async fn late_predictions_join_the_tree_and_stale_ones_are_dropped() {
        let (sender, mut receiver) = mpsc::channel(8);
        let service = WindowService {
            controller: WindowController::new(sender),
            candidate_request: tokio::sync::Mutex::default(),
        };
        let send = |id: &str, activate: bool, texts: &[&str], tree: Option<ConversionTree>| {
            let request = SetCandidateRequest {
                candidates: texts.iter().map(|text| (*text).into()).collect(),
                request_id: id.into(),
                activate,
                tree,
                ..Default::default()
            };
            service.set_candidate(Request::new(request))
        };
        send("typing", true, &[], Some(tree("今日"))).await.unwrap();
        send("old", false, &["古い予測"], None).await.unwrap();
        send("typing", false, &["今日は", "今日も"], None)
            .await
            .unwrap();
        // A background tree for the same input replaces the shown one.
        send("typing", false, &[], Some(tree("京"))).await.unwrap();
        // New input without a tree shows predictions as a list again.
        send("next", true, &[], None).await.unwrap();
        send("next", false, &["予測"], None).await.unwrap();
        send("typing", false, &["遅れた予測"], None).await.unwrap();
        let mut shown = Vec::new();
        while let Ok(WindowAction::SetCandidate { candidates, tree }) = receiver.try_recv() {
            shown.push((candidates.len(), tree));
        }
        assert_eq!(shown.len(), 5);
        let first = shown[0].1.as_ref().unwrap();
        assert_eq!(first.active_clause, -1);
        assert_eq!(first.active_branch, None);
        let merged = shown[1].1.as_ref().unwrap();
        assert_eq!(merged.tree.clauses[0].text, "今日");
        assert_eq!(merged.tree.predictions, ["今日は", "今日も"]);
        assert_eq!(shown[2].1.as_ref().unwrap().tree.clauses[0].text, "京");
        assert!(shown[3].1.is_none());
        assert_eq!(shown[4], (1, None));
    }
}
