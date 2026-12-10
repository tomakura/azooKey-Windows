use anyhow::{Context as _, Result};
use tao::{
    dpi::LogicalSize,
    event_loop::EventLoop,
    platform::windows::{WindowBuilderExtWindows, WindowExtWindows},
    window::{Window, WindowBuilder},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        SetWindowLongW, GWL_EXSTYLE, GWL_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP,
    },
};
use wry::{WebContext, WebViewBuilder};

use crate::UserEvent;

pub fn create_candidate_window(event_loop: &EventLoop<UserEvent>) -> Result<Window> {
    let window = WindowBuilder::new()
        .with_decorations(false)
        .with_title("CandidateList")
        // Avoid tao's 800x600 default before the first content measurement arrives.
        .with_inner_size(LogicalSize::new(140.0, 60.0))
        .with_focused(false)
        .with_visible(false)
        .with_undecorated_shadow(false)
        .with_transparent(true)
        .build(event_loop)
        .context("Failed to create window")?;

    let hwnd = window.hwnd() as *mut std::ffi::c_void;

    // set extended window style
    // https://docs.microsoft.com/en-us/windows/win32/winmsg/extended-window-styles
    // https://docs.microsoft.com/en-us/windows/win32/winmsg/window-styles
    unsafe {
        let exnewstyle = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0;
        SetWindowLongW(HWND(hwnd), GWL_EXSTYLE, exnewstyle as i32);

        let style = WS_POPUP.0;
        SetWindowLongW(HWND(hwnd), GWL_STYLE, style as i32);
    };

    Ok(window)
}

fn build_candidate_html() -> String {
    let style = format!("<style id=\"user-theme\">{}</style>", theme_css());
    [CANDIDATE_HTML_HEAD, style.as_str(), CANDIDATE_HTML_TAIL].concat()
}

pub fn theme_css() -> String {
    let config = shared::AppConfig::read_cached();
    let appearance = &config.appearance;

    if appearance.custom_css_enabled {
        appearance.custom_css.clone()
    } else {
        let is_custom = appearance.background_color != "#FFFFFF"
            || appearance.accent_color != "#2CB5FF"
            || appearance.text_color != "#000000";
        if is_custom {
            let bg = &appearance.background_color;
            let accent = &appearance.accent_color;
            let fg = &appearance.text_color;
            let sel_bg = format!("{accent}33");
            format!(
                ":root{{--bg:{bg};--accent:{accent};--fg:{fg};--sel-bg:{sel_bg};}}\
                 body{{color:var(--fg);}}\
                 main{{background-color:var(--bg);border-color:color-mix(in srgb,var(--fg) 15%,transparent);}}\
                 li[data-selected]{{background-color:var(--sel-bg);outline-color:var(--accent);}}"
            )
        } else {
            String::new()
        }
    }
}

const CANDIDATE_HTML_HEAD: &str = r##"<!DOCTYPE html>
        <html>
            <head>
                <style>
                    body, html {
                        overscroll-behavior: none;
                    }
                    body {
                        margin: 0;
                        padding: 5px;
                        overflow: hidden;
                        filter: drop-shadow(0 2px 3px rgba(0, 0, 0, 0.12));
                    }
                    main {
                        display: inline-flex;
                        flex-direction: column;
                        width: max-content;
                        min-width: 120px;
                        max-width: 380px;
                        padding: 4px;
                        border: 1px solid #E4E4E4;
                        border-radius: 8px;
                        background-color: #FFFFFF;
                        box-sizing: border-box;
                    }
                    ol {
                        margin: 0;
                        padding: 0;
                        overflow-y: auto;
                        scroll-snap-type: y proximity;
                        list-style-position: inside;
                        list-style-type: none;
                        user-select: none;
                        cursor: pointer;

                        &.scrollable {
                            /* Reserve scrollbar + breathing room so max-content does not clip text. */
                            padding-right: 7px;
                        }

                        &::-webkit-scrollbar {
                            width: 4px;
                        }

                        &::-webkit-scrollbar-thumb {
                            background-color: #BCBCBC;
                            border-radius: 10px;
                        }
                    }
                    li {
                        padding: 3px 8px 3px 6px;
                        font-size: 0.875rem;
                        line-height: 1.35;
                        display: flex;
                        align-items: center;
                        gap: 6px;
                        border-radius: 4px;
                        scroll-snap-align: start;

                        &::before {
                            content: attr(data-shortcut);
                            color: #636363;
                            font-weight: bold;
                            font-size: 0.72rem;
                            width: 0.85rem;
                            flex-shrink: 0;
                            text-align: center;
                        }

                        &[data-selected] {
                            background-color: #D4F0FF;
                            outline: 1px solid #2CB5FF;
                            outline-offset: -1px;
                        }
                    }
                    .candidate-text {
                        flex: 1;
                        min-width: 0;
                        overflow: hidden;
                        text-overflow: ellipsis;
                        white-space: nowrap;
                    }
                    .candidate-subtext {
                        color: #757575;
                        font-size: 0.75rem;
                        flex-shrink: 0;
                        max-width: 12em;
                        overflow: hidden;
                        text-overflow: ellipsis;
                        white-space: nowrap;
                    }
                    .candidate-subtext:empty {
                        display: none;
                    }
                    footer {
                        display: flex;
                        justify-content: space-between;
                        align-items: center;
                        margin-top: 3px;
                        padding: 4px 2px 1px 2px;
                        border-top: 1px solid #E4E4E4;
                        font-size: 0.75rem;
                        user-select: none;
                    }

                    /* Tree style: clauses side by side, alternatives below each clause. */
                    body[data-mode="tree"] main { display: none; }
                    body:not([data-mode="tree"]) #tree { display: none; }
                    body[data-mode="tree"] { overflow: hidden; }
                    #tree {
                        --tree-fg: #1F2328;
                        --tree-muted: #57606A;
                        --tree-line: rgba(31, 35, 40, 0.3);
                        --tree-surface: rgba(255, 255, 255, 0.94);
                        --tree-soft: rgba(255, 255, 255, 0.86);
                        --tree-select: var(--accent, #2CB5FF);
                        --zenzai: #8B5CF6;
                        --stable: #2F7DE1;
                        --contested: #E8890C;
                        --unknown: #8C959F;
                        display: inline-flex;
                        flex-direction: column;
                        gap: 6px;
                        width: max-content;
                        box-sizing: border-box;
                        padding: 2px;
                        color: var(--tree-fg);
                        font-size: 0.85rem;
                        user-select: none;
                        cursor: default;
                    }
                    #tree.bg-transparent {
                        filter: drop-shadow(0 1px 2px rgba(0, 0, 0, 0.28));
                    }
                    #tree.bg-translucent {
                        padding: 8px 10px;
                        border: 1px solid rgba(0, 0, 0, 0.08);
                        border-radius: 12px;
                        background: rgba(255, 255, 255, 0.8);
                        backdrop-filter: blur(12px);
                    }
                    #tree.bg-solid {
                        --tree-fg: var(--fg, #1F2328);
                        --tree-surface: var(--bg, #FFFFFF);
                        --tree-soft: color-mix(in srgb, var(--tree-fg) 5%, var(--tree-surface));
                        padding: 8px 10px;
                        border: 1px solid color-mix(in srgb, var(--tree-fg) 15%, transparent);
                        border-radius: 10px;
                        background: var(--tree-surface);
                    }
                    .tree-banner {
                        align-self: flex-start;
                        display: inline-flex;
                        align-items: center;
                        gap: 6px;
                        max-width: 100%;
                        box-sizing: border-box;
                        padding: 3px 10px;
                        border: 1px solid color-mix(in srgb, var(--zenzai) 45%, transparent);
                        border-radius: 999px;
                        background: color-mix(in srgb, var(--zenzai) 12%, var(--tree-surface));
                    }
                    .tree-spark { color: var(--zenzai); }
                    .tree-banner-text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
                    .tree-key { color: var(--tree-muted); font-size: 0.7rem; font-weight: bold; }
                    .tree-scroller { max-width: 100%; overflow-x: auto; overflow-y: hidden; }
                    .tree-scroller::-webkit-scrollbar { height: 4px; }
                    .tree-scroller::-webkit-scrollbar-thumb { background-color: #BCBCBC; border-radius: 4px; }
                    .tree-chain { display: flex; align-items: flex-start; width: max-content; padding: 8px 6px 2px; }
                    .tree-edge { flex: none; width: 14px; height: 2px; margin-top: 15px; background: var(--tree-line); }
                    .tree-clause { --node: var(--unknown); display: flex; flex-direction: column; align-items: flex-start; }
                    .tree-clause.zenzai { --node: var(--zenzai); }
                    .tree-clause.stable { --node: var(--stable); }
                    .tree-clause.contested { --node: var(--contested); }
                    .tree-node {
                        position: relative;
                        display: inline-flex;
                        align-items: center;
                        height: 32px;
                        box-sizing: border-box;
                        padding: 0 12px;
                        border: 1.5px solid var(--node);
                        border-radius: 999px;
                        background: color-mix(in srgb, var(--node) 16%, var(--tree-surface));
                        font-size: 0.95rem;
                        white-space: nowrap;
                    }
                    .tree-clause.active .tree-node {
                        box-shadow: 0 0 0 2px var(--tree-surface), 0 0 0 4px var(--tree-select);
                    }
                    .tree-badge {
                        position: absolute;
                        top: -7px;
                        right: -6px;
                        display: flex;
                        align-items: center;
                        justify-content: center;
                        width: 16px;
                        height: 16px;
                        border-radius: 50%;
                        background: var(--zenzai);
                        color: #FFFFFF;
                        font-size: 10px;
                    }
                    .tree-prob {
                        align-self: center;
                        margin-top: 2px;
                        padding: 0 5px;
                        border-radius: 6px;
                        background: var(--tree-soft);
                        color: var(--node);
                        font-size: 0.68rem;
                        font-weight: 600;
                        font-variant-numeric: tabular-nums;
                    }
                    .tree-branches {
                        display: flex;
                        flex-direction: column;
                        gap: 3px;
                        margin: 2px 0 0 14px;
                        padding: 0 0 0 8px;
                        border-left: 1.5px solid var(--tree-line);
                        list-style: none;
                    }
                    .tree-branches.selectable { max-height: 138px; overflow-y: auto; scroll-snap-type: y proximity; }
                    .tree-branches.selectable::-webkit-scrollbar { width: 4px; }
                    .tree-branches.selectable::-webkit-scrollbar-thumb { background-color: #BCBCBC; border-radius: 4px; }
                    .tree-branch {
                        position: relative;
                        display: flex;
                        align-items: center;
                        gap: 6px;
                        padding: 2px 8px;
                        border-radius: 8px;
                        background: var(--tree-soft);
                        font-size: 0.8rem;
                        white-space: nowrap;
                        scroll-snap-align: start;
                    }
                    .tree-branch::before {
                        content: '';
                        position: absolute;
                        top: 50%;
                        left: -8px;
                        width: 7px;
                        height: 1.5px;
                        background: var(--tree-line);
                    }
                    .tree-branches.selectable .tree-branch { padding: 3px 8px; font-size: 0.85rem; }
                    .tree-branch-prob { color: var(--tree-muted); font-size: 0.65rem; font-variant-numeric: tabular-nums; }
                    .tree-more { color: var(--tree-muted); font-size: 0.7rem; }
                    #tree [data-selected] {
                        background: color-mix(in srgb, var(--tree-select) 22%, var(--tree-surface));
                        outline: 1.5px solid var(--tree-select);
                        outline-offset: -1.5px;
                    }
                    .tree-whole {
                        display: flex;
                        flex-direction: column;
                        gap: 2px;
                        max-height: 122px;
                        margin: 0;
                        padding: 4px 0 0;
                        border-top: 1px solid var(--tree-line);
                        overflow-y: auto;
                        list-style: none;
                    }
                    .tree-whole-item {
                        display: flex;
                        align-items: center;
                        gap: 8px;
                        padding: 2px 8px;
                        border-radius: 6px;
                        background: var(--tree-soft);
                        white-space: nowrap;
                    }

                    @media (prefers-color-scheme: dark) {
                        body {
                            color: #FFFFFF;
                        }
                        main {
                            border: 1px solid #424242;
                            background-color: #1E1E1E;
                        }
                        ol::-webkit-scrollbar-thumb {
                            background-color: #757575;
                        }
                        li {
                            color: #E0E0E0;

                            &::before {
                                color: #BDBDBD;
                            }

                            &[data-selected] {
                                background-color: #3949AB;
                                outline: 1px solid #5C6BC0;
                            }
                        }
                        .candidate-subtext {
                            color: #BDBDBD;
                        }

                        footer {
                            border-top: 1px solid #424242;
                        }

                        #tree {
                            --tree-fg: #F0F0F0;
                            --tree-muted: #B0B8C1;
                            --tree-line: rgba(240, 240, 240, 0.32);
                            --tree-surface: rgba(32, 32, 32, 0.94);
                            --tree-soft: rgba(40, 40, 40, 0.86);
                            --zenzai: #A78BFA;
                            --stable: #60A5FA;
                            --contested: #F5A524;
                        }
                        #tree.bg-translucent {
                            border-color: rgba(255, 255, 255, 0.1);
                            background: rgba(30, 30, 30, 0.78);
                        }
                        #tree.bg-solid {
                            --tree-fg: var(--fg, #F0F0F0);
                            --tree-surface: var(--bg, #1E1E1E);
                        }
                    }
                </style>"##;

const CANDIDATE_HTML_TAIL: &str = r##"
                <script>
                    function updateTheme(css) {
                        document.getElementById('user-theme').textContent = css;
                    }

                    let treeState = null;

                    function setMode(mode) {
                        document.body.dataset.mode = mode;
                    }

                    function treeElement(tag, className, text) {
                        const element = document.createElement(tag);
                        if (className) element.className = className;
                        if (text !== undefined) element.textContent = text;
                        return element;
                    }

                    function shortcutFor(index) {
                        return index < 9 ? String(index + 1) : (index === 9 ? '0' : '');
                    }

                    // Purple: Zenzai chose against the statistics. Blue: stable. Orange: contested.
                    function clauseKind(clause) {
                        if (clause.zenzai_corrected) return 'zenzai';
                        if (clause.probability < 0) return 'unknown';
                        return clause.high_confidence ? 'stable' : 'contested';
                    }

                    function updateTree(state) {
                        setMode('tree');
                        treeState = state;
                        renderTree();
                    }

                    function renderTree() {
                        const state = treeState;
                        const root = document.getElementById('tree');
                        root.className = 'bg-' + (state.background || 'transparent');
                        root.style.maxWidth = state.maxWidth > 0 ? state.maxWidth + 'px' : '';
                        root.replaceChildren();
                        const tree = state.tree || {};
                        const predictions = (tree.predictions || []).filter((text) => text);
                        if (predictions.length) {
                            const banner = treeElement('div', 'tree-banner');
                            banner.append(treeElement('span', 'tree-spark', '✦'));
                            banner.append(treeElement('span', 'tree-banner-text', predictions[0]));
                            banner.append(treeElement('span', 'tree-key', 'Tab'));
                            root.append(banner);
                        }
                        const active = state.activeClause ?? -1;
                        const selection = state.activeBranch;
                        const scroller = treeElement('div', 'tree-scroller');
                        const chain = treeElement('div', 'tree-chain');
                        (tree.clauses || []).forEach((clause, index) => {
                            if (index > 0) chain.append(treeElement('div', 'tree-edge'));
                            const column = treeElement('div', 'tree-clause ' + clauseKind(clause));
                            const isActive = index === active;
                            if (isActive) column.classList.add('active');
                            const node = treeElement('div', 'tree-node');
                            node.append(treeElement('span', 'tree-node-text', clause.text));
                            if (clause.zenzai_corrected) node.append(treeElement('span', 'tree-badge', '✦'));
                            column.append(node);
                            column.append(treeElement('div', 'tree-prob', clause.probability >= 0 ? String(clause.probability) : '–'));
                            const branches = clause.branches || [];
                            // The clause being converted lists every candidate; others their best few.
                            const shown = isActive ? branches : branches.slice(0, 3);
                            if (shown.length) {
                                const list = treeElement('ol', 'tree-branches' + (isActive ? ' selectable' : ''));
                                shown.forEach((branch, position) => {
                                    const item = treeElement('li', 'tree-branch');
                                    if (isActive) {
                                        item.append(treeElement('span', 'tree-key', shortcutFor(position)));
                                        if (position === selection) item.setAttribute('data-selected', '');
                                    }
                                    item.append(treeElement('span', 'tree-branch-text', branch.text));
                                    if (branch.probability >= 0) {
                                        item.append(treeElement('span', 'tree-branch-prob', String(branch.probability)));
                                    }
                                    list.append(item);
                                });
                                if (!isActive && branches.length > shown.length) {
                                    list.append(treeElement('li', 'tree-branch tree-more', '+' + (branches.length - shown.length)));
                                }
                                column.append(list);
                            }
                            chain.append(column);
                        });
                        scroller.append(chain);
                        root.append(scroller);
                        // Converting the whole sentence: number keys pick from the sentence list.
                        const items = state.items || [];
                        if (active < 0 && selection !== null && selection !== undefined && items.length > 1) {
                            const list = treeElement('ol', 'tree-whole');
                            items.forEach((candidate, position) => {
                                const item = treeElement('li', 'tree-whole-item');
                                item.append(treeElement('span', 'tree-key', shortcutFor(position)));
                                item.append(treeElement('span', 'tree-whole-text', candidate.text));
                                if (position === selection) item.setAttribute('data-selected', '');
                                list.append(item);
                            });
                            root.append(list);
                        }
                        requestAnimationFrame(() => {
                            const focus = chain.querySelector('.tree-clause.active') || chain.lastElementChild;
                            if (focus) focus.scrollIntoView({ behavior: 'instant', block: 'nearest', inline: 'nearest' });
                            const selected = root.querySelector('[data-selected]');
                            if (selected) selected.scrollIntoView({ behavior: 'instant', block: 'nearest', inline: 'nearest' });
                            const rect = root.getBoundingClientRect();
                            const body = window.getComputedStyle(document.body);
                            window.ipc.postMessage(JSON.stringify({
                                type: 'resize',
                                mode: 'tree',
                                width: Math.ceil(rect.width + parseFloat(body.paddingLeft) + parseFloat(body.paddingRight)),
                                height: Math.ceil(rect.height + parseFloat(body.paddingTop) + parseFloat(body.paddingBottom))
                            }));
                        });
                    }

                    const MAX_VISIBLE_LIST_ITEMS = 5;

                    function measureAndResizeList() {
                        const candidateList = document.getElementById('candidate-list');
                        if (!candidateList.children.length) {
                            return;
                        }

                        const scrollable = candidateList.children.length > MAX_VISIBLE_LIST_ITEMS;
                        candidateList.classList.toggle('scrollable', scrollable);
                        const itemHeight = candidateList.children[0].getBoundingClientRect().height;
                        candidateList.style.maxHeight = scrollable
                            ? Math.ceil(itemHeight * MAX_VISIBLE_LIST_ITEMS) + 'px'
                            : '';

                        const main = document.querySelector('main');
                        const rect = main.getBoundingClientRect();
                        const body = window.getComputedStyle(document.body);
                        window.ipc.postMessage(JSON.stringify({
                            type: 'resize',
                            mode: 'list',
                            width: Math.ceil(rect.width + parseFloat(body.paddingLeft) + parseFloat(body.paddingRight)),
                            height: Math.ceil(rect.height + parseFloat(body.paddingTop) + parseFloat(body.paddingBottom))
                        }));
                    }

                    function updateCandidates(payload) {
                        setMode('list');
                        const isState = payload && !Array.isArray(payload);
                        const candidates = isState ? (payload.items || []) : (payload || []);
                        const main = document.querySelector('main');
                        if (isState && payload.maxWidth > 0) {
                            main.style.maxWidth = payload.maxWidth + 'px';
                        } else {
                            main.style.maxWidth = '';
                        }

                        const candidateList = document.getElementById('candidate-list');

                        const existingItems = Array.from(candidateList.children);

                        candidates.forEach((candidate, index) => {
                            const item = typeof candidate === 'string' ? { text: candidate, subtext: '' } : candidate;
                            const shortcut = index < 9 ? String(index + 1) : (index === 9 ? '0' : '');
                            if (existingItems[index]) {
                                existingItems[index].dataset.shortcut = shortcut;
                                existingItems[index].querySelector('.candidate-text').textContent = item.text;
                                existingItems[index].querySelector('.candidate-subtext').textContent = item.subtext || '';
                            } else {
                                const li = document.createElement('li');
                                li.dataset.shortcut = shortcut;
                                const text = document.createElement('span');
                                text.className = 'candidate-text';
                                text.textContent = item.text;
                                const subtext = document.createElement('span');
                                subtext.className = 'candidate-subtext';
                                subtext.textContent = item.subtext || '';
                                li.appendChild(text);
                                li.appendChild(subtext);
                                candidateList.appendChild(li);
                            }
                        });

                        while (existingItems.length > candidates.length) {
                            candidateList.removeChild(existingItems.pop());
                        }

                        measureAndResizeList();
                    }

                    function updateSelection(index) {
                        if (document.body.dataset.mode === 'tree') {
                            if (treeState) {
                                treeState.activeBranch = index;
                                renderTree();
                            }
                            return;
                        }
                        const candidateList = document.getElementById('candidate-list');
                        if (!candidateList.children.length || !candidateList.children[index]) {
                            return;
                        }
                        const selected = candidateList.querySelector('[data-selected]');
                        if (selected) {
                            selected.removeAttribute('data-selected');
                        }

                        candidateList.children[index].setAttribute('data-selected', '');

                        const groupSize = MAX_VISIBLE_LIST_ITEMS;
                        const groupIndex = Math.floor(index / groupSize);
                        const scrollToIndex = groupIndex * groupSize;

                        if (index === scrollToIndex || !isElementInView(candidateList.children[index], candidateList)) {
                            candidateList.children[scrollToIndex].scrollIntoView({ behavior: "instant", block: "start", inline: "start" });
                        }
                    }

                    function isElementInView(element, container) {
                        const containerRect = container.getBoundingClientRect();
                        const elementRect = element.getBoundingClientRect();

                        return (
                            elementRect.top >= containerRect.top &&
                            elementRect.bottom <= containerRect.bottom
                        );
                    }
                </script>
            </head>
            <body>
                <div id="tree"></div>
                <main>
                    <ol id="candidate-list">
                    </ol>
                    <footer>
                        <svg width="16" height="11" viewBox="0 0 22 16" fill="none" xmlns="http://www.w3.org/2000/svg">
                            <path d="M3.5 8C4.59202 9.04403 7.54398 10.3978 13.5068 9.93754M1.25349 5.39919C2.77722 0.413397 8.08911 0.79692 10.9673 1.24436C14.2687 1.71311 20.8969 3.82675 20.9985 8.53129C21.1255 14.412 13.1894 15.3069 10.0784 14.9233C6.96748 14.5398 -0.46071 13.0696 1.25349 5.39919Z" stroke="#838384" stroke-width="1.5" stroke-linecap="round"/>
                        </svg>
                    </footer>
                </main>
            </body>
        </html>"##;

pub fn create_candidate_webview<'a>(web_context: &'a mut WebContext) -> Result<WebViewBuilder<'a>> {
    let html = build_candidate_html();
    let webview_builder = WebViewBuilder::with_web_context(web_context)
        .with_transparent(true)
        .with_html(html);
    Ok(webview_builder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_html_uses_standards_mode_and_content_measured_list_layout() {
        let html = build_candidate_html();
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains(".candidate-subtext:empty"));
        assert!(html.contains("function measureAndResizeList()"));
        assert!(html.contains("mode: 'list'"));
        assert!(html.contains("mode: 'tree'"));
        assert!(!html.contains("function adjustWindowSize()"));
    }
}
