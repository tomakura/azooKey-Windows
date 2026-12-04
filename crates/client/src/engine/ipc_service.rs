use anyhow::Result;
use hyper_util::rt::TokioIo;
use shared::proto::{
    azookey_service_client::AzookeyServiceClient, window_service_client::WindowServiceClient,
    ConversionTree,
};
use std::os::windows::io::AsRawHandle as _;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{net::windows::named_pipe::ClientOptions, time};
use tonic::transport::Endpoint;
use tower::service_fn;
use windows::Win32::Foundation::ERROR_PIPE_BUSY;

// connect to kkc server
#[derive(Debug, Clone)]
pub struct IPCService {
    // kkc server client
    azookey_client: AzookeyServiceClient<tonic::transport::channel::Channel>,
    // candidate window server client
    window_client: WindowServiceClient<tonic::transport::channel::Channel>,
    runtime: Arc<tokio::runtime::Runtime>,
    prediction: Arc<Mutex<PredictionState>>,
    context: Arc<Mutex<String>>,
    right_context: Arc<Mutex<String>>,
    raw_input: Arc<Mutex<String>>,
    tree_cache: Arc<Mutex<TreeCache>>,
    // The last tree shown while typing, kept on screen until the next one arrives.
    preview_tree: Arc<Mutex<Option<ConversionTree>>>,
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// The inputs a normal conversion depends on; any change makes a cached tree stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeKey {
    pub reading: String,
    pub context: String,
    pub right_context: String,
    pub raw_input: String,
}

/// The last normal conversion made with a tree, reused when Space or an arrow key follows
/// without any change to the reading or its context.
#[derive(Debug, Default)]
pub struct TreeCache {
    entry: Option<(TreeKey, Candidates)>,
}

impl TreeCache {
    pub fn get(&self, key: &TreeKey) -> Option<Candidates> {
        self.entry
            .as_ref()
            .filter(|(cached, _)| cached == key)
            .map(|(_, candidates)| candidates.clone())
    }

    pub fn store(&mut self, key: TreeKey, candidates: Candidates) {
        self.entry = Some((key, candidates));
    }

    pub fn clear(&mut self) {
        self.entry = None;
    }
}

/// What the tree-style candidate window highlights.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeView {
    pub tree: Option<ConversionTree>,
    /// The clause being converted; -1 for the whole conversion.
    pub active_clause: Option<i32>,
    /// The selected candidate; None while typing.
    pub active_branch: Option<i32>,
}

impl TreeView {
    /// The whole conversion with `selection` among the candidate list.
    pub fn whole(tree: Option<ConversionTree>, selection: Option<i32>) -> Self {
        Self {
            tree,
            active_clause: Some(-1),
            active_branch: selection,
        }
    }
}

fn tree_settings() -> (bool, bool) {
    let config = shared::AppConfig::read_cached();
    (
        config.appearance.is_tree(),
        config.appearance.tree_live_preview,
    )
}

/// Split a response that also carries predictions into the conversion and the predictions.
fn split_predictions(candidates: Candidates) -> (Candidates, Candidates) {
    let mut normal = Candidates {
        hiragana: candidates.hiragana.clone(),
        raw_input: candidates.raw_input.clone(),
        tree: candidates.tree.clone(),
        ..Candidates::default()
    };
    let mut predictions = Candidates {
        hiragana: candidates.hiragana.clone(),
        raw_input: candidates.raw_input.clone(),
        ..Candidates::default()
    };
    for index in 0..candidates.texts.len() {
        let target = if candidates.is_prediction[index] {
            &mut predictions
        } else {
            &mut normal
        };
        target.texts.push(candidates.texts[index].clone());
        target.sub_texts.push(candidates.sub_texts[index].clone());
        target
            .corresponding_count
            .push(candidates.corresponding_count[index]);
        target.is_prediction.push(candidates.is_prediction[index]);
        target.clauses.push(candidates.clauses[index].clone());
    }
    (normal, predictions)
}

#[derive(Debug, Default)]
struct PredictionState {
    request_id: String,
    reading: String,
    result: Option<std::result::Result<Candidates, String>>,
    task: Option<tokio::task::AbortHandle>,
}

fn request_id() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        NEXT_REQUEST.fetch_add(1, Ordering::Relaxed)
    )
}

impl From<shared::proto::ComposingText> for Candidates {
    fn from(text: shared::proto::ComposingText) -> Self {
        Self {
            texts: text.suggestions.iter().map(|s| s.text.clone()).collect(),
            sub_texts: text.suggestions.iter().map(|s| s.subtext.clone()).collect(),
            corresponding_count: text
                .suggestions
                .iter()
                .map(|s| s.corresponding_count)
                .collect(),
            is_prediction: text.suggestions.iter().map(|s| s.is_prediction).collect(),
            hiragana: text.hiragana,
            raw_input: text.raw_input,
            clauses: text.suggestions.iter().map(|s| s.clauses.clone()).collect(),
            tree: text.tree,
        }
    }
}

fn window_candidates(
    candidates: &Candidates,
    request_id: String,
    activate: bool,
    view: TreeView,
) -> shared::proto::SetCandidateRequest {
    shared::proto::SetCandidateRequest {
        candidates: candidates.texts.clone(),
        candidate_items: candidates
            .texts
            .iter()
            .enumerate()
            .map(|(index, text)| shared::proto::CandidateItem {
                text: text.clone(),
                subtext: if candidates.is_prediction.get(index) == Some(&true) {
                    "予測 · Tab".to_string()
                } else {
                    candidates.sub_texts.get(index).cloned().unwrap_or_default()
                },
            })
            .collect(),
        request_id,
        activate,
        tree: view.tree,
        active_clause_index: view.active_clause,
        active_branch_index: view.active_branch,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Candidates {
    pub texts: Vec<String>,
    pub sub_texts: Vec<String>,
    pub hiragana: String,
    pub corresponding_count: Vec<i32>,
    pub is_prediction: Vec<bool>,
    pub raw_input: String,
    pub clauses: Vec<Vec<shared::proto::ConversionClause>>,
    /// The first conversion split into clauses, when the tree style asked for it.
    pub tree: Option<ConversionTree>,
}

impl Candidates {
    pub fn is_latin_input(&self) -> bool {
        self.raw_input.is_ascii()
            && self
                .raw_input
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase())
    }
}

impl IPCService {
    pub fn new() -> Result<Self> {
        let runtime = tokio::runtime::Runtime::new()?;

        let server_channel = runtime.block_on(
            Endpoint::try_from("http://[::]:50051")?.connect_with_connector(service_fn(
                |_| async {
                    let client = loop {
                        match ClientOptions::new().open(shared::pipe_path("azookey_server")) {
                            Ok(client) => {
                                shared::verify_pipe_server(client.as_raw_handle())?;
                                break client;
                            }
                            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => (),
                            Err(e) => return Err(e),
                        }

                        time::sleep(Duration::from_millis(50)).await;
                    };

                    Ok::<_, std::io::Error>(TokioIo::new(client))
                },
            )),
        )?;

        let ui_channel = runtime.block_on(
            Endpoint::try_from("http://[::]:50052")?.connect_with_connector(service_fn(
                |_| async {
                    let client = loop {
                        match ClientOptions::new().open(shared::pipe_path("azookey_ui")) {
                            Ok(client) => {
                                shared::verify_pipe_server(client.as_raw_handle())?;
                                break client;
                            }
                            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) => (),
                            Err(e) => return Err(e),
                        }

                        time::sleep(Duration::from_millis(50)).await;
                    };

                    Ok::<_, std::io::Error>(TokioIo::new(client))
                },
            )),
        )?;

        let azookey_client = AzookeyServiceClient::new(server_channel);
        let window_client = WindowServiceClient::new(ui_channel);
        tracing::debug!("Connected to server: {:?}", azookey_client);

        Ok(Self {
            azookey_client,
            window_client,
            runtime: Arc::new(runtime),
            prediction: Arc::default(),
            context: Arc::default(),
            right_context: Arc::default(),
            raw_input: Arc::default(),
            tree_cache: Arc::default(),
            preview_tree: Arc::default(),
        })
    }
}

// implement methods to interact with kkc server
impl IPCService {
    #[tracing::instrument]
    pub fn append_text(&mut self, text: String) -> anyhow::Result<Candidates> {
        let request = tonic::Request::new(shared::proto::AppendTextRequest {
            text_to_append: text,
            preview_only: true,
        });

        let response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.append_text(request))?;
        let composing_text = response.into_inner().composing_text;

        let candidates = if let Some(composing_text) = composing_text {
            Candidates {
                texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.text.clone())
                    .collect(),
                sub_texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.subtext.clone())
                    .collect(),
                is_prediction: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.is_prediction)
                    .collect(),
                hiragana: composing_text.hiragana,
                raw_input: composing_text.raw_input,
                clauses: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.clauses.clone())
                    .collect(),
                corresponding_count: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.corresponding_count)
                    .collect(),
                tree: None,
            }
        } else {
            anyhow::bail!("composing_text is None");
        };

        self.live_candidates(candidates)
    }

    #[tracing::instrument]
    pub fn remove_text(&mut self) -> anyhow::Result<Candidates> {
        let request = tonic::Request::new(shared::proto::RemoveTextRequest { preview_only: true });
        let response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.remove_text(request))?;
        let composing_text = response.into_inner().composing_text;

        let candidates = if let Some(composing_text) = composing_text {
            Candidates {
                texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.text.clone())
                    .collect(),
                sub_texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.subtext.clone())
                    .collect(),
                is_prediction: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.is_prediction)
                    .collect(),
                hiragana: composing_text.hiragana,
                raw_input: composing_text.raw_input,
                clauses: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.clauses.clone())
                    .collect(),
                corresponding_count: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.corresponding_count)
                    .collect(),
                tree: None,
            }
        } else {
            anyhow::bail!("composing_text is None");
        };

        self.live_candidates(candidates)
    }

    #[tracing::instrument]
    pub fn clear_text(&mut self) -> anyhow::Result<()> {
        self.set_candidates(&Candidates::default())?;
        self.clear_tree_state()?;
        let request = tonic::Request::new(shared::proto::ClearTextRequest { preview_only: true });
        let _response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.clear_text(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn shrink_text(&mut self, offset: i32) -> anyhow::Result<Candidates> {
        let request = tonic::Request::new(shared::proto::ShrinkTextRequest {
            offset,
            preview_only: true,
        });
        let response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.shrink_text(request))?;
        let composing_text = response.into_inner().composing_text;

        let candidates = if let Some(composing_text) = composing_text {
            Candidates {
                texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.text.clone())
                    .collect(),
                sub_texts: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.subtext.clone())
                    .collect(),
                is_prediction: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.is_prediction)
                    .collect(),
                hiragana: composing_text.hiragana,
                raw_input: composing_text.raw_input,
                clauses: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.clauses.clone())
                    .collect(),
                corresponding_count: composing_text
                    .suggestions
                    .iter()
                    .map(|s| s.corresponding_count)
                    .collect(),
                tree: None,
            }
        } else {
            anyhow::bail!("composing_text is None");
        };

        Ok(candidates)
    }

    /// A committed or abandoned composition leaves nothing to reuse: learning may change the
    /// next conversion of the same reading.
    fn clear_tree_state(&self) -> Result<()> {
        self.cancel_prediction()?;
        self.tree_cache
            .lock()
            .map_err(|_| anyhow::anyhow!("Tree cache mutex poisoned"))?
            .clear();
        *self
            .preview_tree
            .lock()
            .map_err(|_| anyhow::anyhow!("Tree mutex poisoned"))? = None;
        Ok(())
    }

    fn tree_key(&self, reading: &str) -> Result<TreeKey> {
        Ok(TreeKey {
            reading: reading.to_string(),
            context: self
                .context
                .lock()
                .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?
                .clone(),
            right_context: self.right_context()?,
            raw_input: self
                .raw_input
                .lock()
                .map_err(|_| anyhow::anyhow!("Input mutex poisoned"))?
                .clone(),
        })
    }

    pub fn set_context(&mut self, context: String, right_context: String) -> anyhow::Result<()> {
        let previous_context = std::mem::replace(
            &mut *self
                .context
                .lock()
                .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?,
            context.clone(),
        );
        let previous_right_context = std::mem::replace(
            &mut *self
                .right_context
                .lock()
                .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?,
            right_context.clone(),
        );
        // A prediction or preview tree made for other surrounding text must not be reused.
        if previous_context != context || previous_right_context != right_context {
            self.clear_tree_state()?;
        }
        Ok(())
    }

    fn right_context(&self) -> Result<String> {
        Ok(self
            .right_context
            .lock()
            .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?
            .clone())
    }

    fn live_candidates(&mut self, candidates: Candidates) -> Result<Candidates> {
        *self
            .raw_input
            .lock()
            .map_err(|_| anyhow::anyhow!("Input mutex poisoned"))? = candidates.raw_input.clone();
        if shared::AppConfig::read_cached().conversion.live_conversion
            && !candidates.is_latin_input()
        {
            self.convert_text(candidates.hiragana, false)
        } else {
            Ok(candidates)
        }
    }

    pub fn cancel_prediction(&self) -> Result<()> {
        let mut state = self
            .prediction
            .lock()
            .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?;
        if let Some(task) = state.task.take() {
            task.abort();
        }
        state.request_id.clear();
        state.result = None;
        Ok(())
    }

    pub fn convert_clause(
        &mut self,
        reading: String,
        before: &str,
        after: &str,
        prediction: bool,
    ) -> Result<Candidates> {
        self.set_candidates(&Candidates::default())?;
        let context = self
            .context
            .lock()
            .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?
            .clone()
            + before;
        // The clauses after this one come before the text after the composition.
        let right_context = after.to_string() + &self.right_context()?;
        let count = shared::grapheme_count(&reading) as i32;
        let request = shared::proto::ConvertTextRequest {
            reading,
            raw_input: String::new(),
            context,
            right_context,
            prediction_only: prediction,
            include_tree: false,
            include_predictions: false,
        };
        let mut response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.convert_text(request))?
            .into_inner()
            .composing_text
            .ok_or_else(|| anyhow::anyhow!("Missing clause candidates"))?;
        response.suggestions.retain(|candidate| {
            candidate.is_prediction == prediction && candidate.corresponding_count == count
        });
        anyhow::ensure!(
            prediction || !response.suggestions.is_empty(),
            "No candidates for the complete clause"
        );
        Ok(response.into())
    }

    pub fn convert_text(&mut self, reading: String, prediction: bool) -> Result<Candidates> {
        let include_tree = !prediction && tree_settings().0;
        let key = self.tree_key(&reading)?;
        let cached = {
            let state = self
                .prediction
                .lock()
                .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?;
            if prediction && state.reading == reading {
                state.result.clone()
            } else {
                None
            }
        };
        // The background conversion made while typing already answered this request.
        let tree_hit = if include_tree {
            self.tree_cache
                .lock()
                .map_err(|_| anyhow::anyhow!("Tree cache mutex poisoned"))?
                .get(&key)
        } else {
            None
        };
        self.set_candidates(&Candidates::default())?;
        if let Some(result) = cached {
            return result.map_err(anyhow::Error::msg);
        }
        if let Some(candidates) = tree_hit {
            return Ok(candidates);
        }
        let request = shared::proto::ConvertTextRequest {
            reading,
            raw_input: key.raw_input.clone(),
            context: key.context.clone(),
            right_context: key.right_context.clone(),
            prediction_only: prediction,
            include_tree,
            include_predictions: false,
        };
        let response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.convert_text(request))?;
        let candidates: Candidates = response
            .into_inner()
            .composing_text
            .ok_or_else(|| anyhow::anyhow!("composing_text is None"))?
            .into();
        if include_tree {
            self.tree_cache
                .lock()
                .map_err(|_| anyhow::anyhow!("Tree cache mutex poisoned"))?
                .store(key, candidates.clone());
        }
        Ok(candidates)
    }

    /// Show what follows a keystroke: the live conversion's tree at once, or with live
    /// conversion off a tree converted in the background, and predictions when they arrive.
    pub fn schedule_prediction(&mut self, typed: &Candidates) -> Result<()> {
        self.cancel_prediction()?;
        let reading = typed.hiragana.clone();
        let id = request_id();
        let (tree_style, live_preview) = tree_settings();
        let config = shared::AppConfig::read_cached();
        let background_tree =
            tree_style && live_preview && !config.conversion.live_conversion && !reading.is_empty();
        let shown_tree = if background_tree {
            self.preview_tree
                .lock()
                .map_err(|_| anyhow::anyhow!("Tree mutex poisoned"))?
                .clone()
        } else if tree_style {
            typed.tree.clone()
        } else {
            None
        };
        let has_tree = shown_tree.is_some();
        self.runtime
            .clone()
            .block_on(self.window_client.set_candidate(window_candidates(
                &Candidates::default(),
                id.clone(),
                true,
                TreeView {
                    tree: shown_tree,
                    ..TreeView::default()
                },
            )))?;
        if background_tree {
            return self.schedule_tree(reading, id);
        }
        if reading.is_empty() || !config.conversion.prediction {
            return Ok(());
        }
        let context = self
            .context
            .lock()
            .map_err(|_| anyhow::anyhow!("Context mutex poisoned"))?
            .clone();
        {
            let mut state = self
                .prediction
                .lock()
                .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?;
            state.request_id = id.clone();
            state.reading = reading.clone();
        }
        let state = self.prediction.clone();
        let mut converter = self.azookey_client.clone();
        let mut window = self.window_client.clone();
        let raw_input = self
            .raw_input
            .lock()
            .map_err(|_| anyhow::anyhow!("Input mutex poisoned"))?
            .clone();
        let right_context = self.right_context()?;
        let task = self.runtime.spawn(async move {
            time::sleep(Duration::from_millis(120)).await;
            let result = async {
                let response = converter
                    .convert_text(shared::proto::ConvertTextRequest {
                        reading,
                        raw_input,
                        context,
                        right_context,
                        prediction_only: true,
                        include_tree: false,
                        include_predictions: false,
                    })
                    .await?;
                Ok::<Candidates, anyhow::Error>(
                    response
                        .into_inner()
                        .composing_text
                        .ok_or_else(|| anyhow::anyhow!("composing_text is None"))?
                        .into(),
                )
            }
            .await
            .map_err(|error| error.to_string());
            {
                let Ok(mut state) = state.lock() else {
                    tracing::error!("Prediction mutex poisoned");
                    return;
                };
                if state.request_id != id {
                    return;
                }
                state.result = Some(result.clone());
            }
            let candidates = match result {
                Ok(candidates) => candidates,
                // A failure would replace the tree, which still shows the conversion.
                Err(error) if has_tree => {
                    tracing::error!("Failed to predict: {error}");
                    return;
                }
                Err(error) => Candidates {
                    texts: vec!["予測を取得できませんでした".into()],
                    sub_texts: vec![error],
                    ..Candidates::default()
                },
            };
            // The window adds these to the tree it shows as the prediction banner.
            if let Err(error) = window
                .set_candidate(window_candidates(
                    &candidates,
                    id,
                    false,
                    TreeView::default(),
                ))
                .await
            {
                tracing::error!("Failed to display prediction: {error}");
            }
        });
        self.prediction
            .lock()
            .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?
            .task = Some(task.abort_handle());
        Ok(())
    }

    /// With live conversion off, convert once in the background after typing pauses, and keep
    /// the result for Space and the arrow keys. Typing never waits for it.
    fn schedule_tree(&mut self, reading: String, id: String) -> Result<()> {
        let key = self.tree_key(&reading)?;
        let predict = shared::AppConfig::read_cached().conversion.prediction;
        {
            let mut state = self
                .prediction
                .lock()
                .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?;
            state.request_id = id.clone();
            state.reading = reading.clone();
        }
        let state = self.prediction.clone();
        let cache = self.tree_cache.clone();
        let preview = self.preview_tree.clone();
        let mut converter = self.azookey_client.clone();
        let mut window = self.window_client.clone();
        let task = self.runtime.spawn(async move {
            time::sleep(Duration::from_millis(100)).await;
            let response = converter
                .convert_text(shared::proto::ConvertTextRequest {
                    reading: reading.clone(),
                    raw_input: key.raw_input.clone(),
                    context: key.context.clone(),
                    right_context: key.right_context.clone(),
                    prediction_only: false,
                    include_tree: true,
                    include_predictions: predict,
                })
                .await;
            let candidates: Candidates =
                match response.map_err(anyhow::Error::from).and_then(|response| {
                    response
                        .into_inner()
                        .composing_text
                        .ok_or_else(|| anyhow::anyhow!("composing_text is None"))
                }) {
                    Ok(text) => text.into(),
                    Err(error) => {
                        tracing::error!("Failed to convert in the background: {error}");
                        if !predict {
                            return;
                        }
                        // Fall back to prediction-only conversion so external conversion errors do
                        // not suppress typing predictions.
                        let fallback = converter
                            .convert_text(shared::proto::ConvertTextRequest {
                                reading,
                                raw_input: key.raw_input.clone(),
                                context: key.context.clone(),
                                right_context: key.right_context.clone(),
                                prediction_only: true,
                                include_tree: false,
                                include_predictions: false,
                            })
                            .await
                            .map_err(anyhow::Error::from)
                            .and_then(|response| {
                                response
                                    .into_inner()
                                    .composing_text
                                    .ok_or_else(|| anyhow::anyhow!("composing_text is None"))
                            })
                            .map(Candidates::from)
                            .map_err(|error| error.to_string());
                        {
                            let Ok(mut state) = state.lock() else {
                                tracing::error!("Prediction mutex poisoned");
                                return;
                            };
                            if state.request_id != id {
                                return;
                            }
                            state.result = Some(fallback.clone());
                        }
                        let Ok(predictions) = fallback else {
                            return;
                        };
                        if let Err(error) = window
                            .set_candidate(window_candidates(
                                &predictions,
                                id,
                                false,
                                TreeView::default(),
                            ))
                            .await
                        {
                            tracing::error!("Failed to display fallback prediction: {error}");
                        }
                        return;
                    }
                };
            let (normal, predictions) = split_predictions(candidates);
            let mut tree = normal.tree.clone();
            if let Some(tree) = tree.as_mut() {
                tree.predictions = predictions.texts.clone();
            }
            if !store_background_tree(
                &state,
                &cache,
                &preview,
                &id,
                key,
                normal,
                predict.then_some(predictions),
                &tree,
            ) {
                return;
            }
            if let Err(error) = window
                .set_candidate(window_candidates(
                    &Candidates::default(),
                    id,
                    false,
                    TreeView {
                        tree,
                        ..TreeView::default()
                    },
                ))
                .await
            {
                tracing::error!("Failed to display the conversion tree: {error}");
            }
        });
        self.prediction
            .lock()
            .map_err(|_| anyhow::anyhow!("Prediction mutex poisoned"))?
            .task = Some(task.abort_handle());
        Ok(())
    }

    pub fn commit_candidate(&mut self, reading: String, text: String) -> anyhow::Result<()> {
        self.clear_tree_state()?;
        let request = tonic::Request::new(shared::proto::CommitCandidateRequest { reading, text });
        let _response = self
            .runtime
            .clone()
            .block_on(self.azookey_client.commit_candidate(request))?;

        Ok(())
    }
}

// implement methods to interact with candidate window server
impl IPCService {
    #[tracing::instrument]
    pub fn show_window(&mut self) -> anyhow::Result<()> {
        let request = tonic::Request::new(shared::proto::EmptyResponse {});
        self.runtime
            .clone()
            .block_on(self.window_client.show_window(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn hide_window(&mut self) -> anyhow::Result<()> {
        self.set_candidates(&Candidates::default())?;
        self.clear_tree_state()?;
        let request = tonic::Request::new(shared::proto::EmptyResponse {});
        self.runtime
            .clone()
            .block_on(self.window_client.hide_window(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn set_window_position(
        &mut self,
        top: i32,
        left: i32,
        bottom: i32,
        right: i32,
    ) -> anyhow::Result<()> {
        let request = tonic::Request::new(shared::proto::SetPositionRequest {
            position: Some(shared::proto::WindowPosition {
                top,
                left,
                bottom,
                right,
            }),
        });
        self.runtime
            .clone()
            .block_on(self.window_client.set_window_position(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn set_candidates(&mut self, candidates: &Candidates) -> anyhow::Result<()> {
        let view = TreeView::whole(candidates.tree.clone(), Some(0));
        self.set_candidates_with_view(candidates, view)
    }

    #[tracing::instrument]
    pub fn set_candidates_with_view(
        &mut self,
        candidates: &Candidates,
        view: TreeView,
    ) -> anyhow::Result<()> {
        self.cancel_prediction()?;
        let request = tonic::Request::new(window_candidates(candidates, request_id(), true, view));
        self.runtime
            .clone()
            .block_on(self.window_client.set_candidate(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn set_selection(&mut self, index: i32) -> anyhow::Result<()> {
        let request = tonic::Request::new(shared::proto::SetSelectionRequest { index });
        self.runtime
            .clone()
            .block_on(self.window_client.set_selection(request))?;

        Ok(())
    }

    #[tracing::instrument]
    pub fn set_input_mode(&mut self, mode: &str) -> anyhow::Result<()> {
        let request = tonic::Request::new(shared::proto::SetInputModeRequest {
            mode: mode.to_string(),
        });
        self.runtime
            .clone()
            .block_on(self.window_client.set_input_mode(request))?;

        Ok(())
    }
}

/// Commit a background tree conversion under the prediction lock so a concurrent clear or commit
/// cannot be overwritten by an older RPC completing after cancellation.
#[allow(clippy::too_many_arguments)]
fn store_background_tree(
    state: &Mutex<PredictionState>,
    cache: &Mutex<TreeCache>,
    preview: &Mutex<Option<shared::proto::ConversionTree>>,
    id: &str,
    key: TreeKey,
    normal: Candidates,
    predictions: Option<Candidates>,
    tree: &Option<shared::proto::ConversionTree>,
) -> bool {
    let Ok(mut state) = state.lock() else {
        tracing::error!("Prediction mutex poisoned");
        return false;
    };
    if state.request_id != id {
        return false;
    }
    if let Some(predictions) = predictions {
        state.result = Some(Ok(predictions));
    }
    if let Ok(mut cache) = cache.lock() {
        cache.store(key, normal);
    }
    if let Ok(mut preview) = preview.lock() {
        preview.clone_from(tree);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(reading: &str, context: &str, right_context: &str, raw_input: &str) -> TreeKey {
        TreeKey {
            reading: reading.into(),
            context: context.into(),
            right_context: right_context.into(),
            raw_input: raw_input.into(),
        }
    }

    #[test]
    fn cached_tree_is_reused_only_for_the_same_reading_and_context() {
        let mut cache = TreeCache::default();
        let typed = key("きょう", "昨日は", "です", "kyou");
        let converted = Candidates {
            texts: vec!["今日".into()],
            tree: Some(ConversionTree::default()),
            ..Candidates::default()
        };
        assert!(cache.get(&typed).is_none());
        cache.store(typed.clone(), converted);
        assert_eq!(cache.get(&typed).unwrap().texts, ["今日"]);
        for changed in [
            key("きょうは", "昨日は", "です", "kyouha"),
            key("きょう", "明日は", "です", "kyou"),
            key("きょう", "昨日は", "でした", "kyou"),
            key("きょう", "昨日は", "です", "kyo u"),
        ] {
            assert!(cache.get(&changed).is_none(), "{changed:?}");
        }
        cache.clear();
        assert!(cache.get(&typed).is_none());
    }

    #[test]
    fn background_results_split_into_conversion_and_predictions() {
        let combined = Candidates {
            texts: vec!["今日".into(), "京".into(), "今日は".into()],
            sub_texts: vec![String::new(); 3],
            hiragana: "きょう".into(),
            corresponding_count: vec![3, 3, 3],
            is_prediction: vec![false, false, true],
            raw_input: "kyou".into(),
            clauses: vec![vec![]; 3],
            tree: Some(ConversionTree::default()),
        };
        let (normal, predictions) = split_predictions(combined);
        assert_eq!(normal.texts, ["今日", "京"]);
        assert!(normal.is_prediction.iter().all(|prediction| !prediction));
        assert!(normal.tree.is_some());
        assert_eq!(predictions.texts, ["今日は"]);
        assert_eq!(predictions.is_prediction, [true]);
        assert!(predictions.tree.is_none());
        assert_eq!(predictions.hiragana, "きょう");
    }

    #[test]
    fn window_request_carries_the_tree_focus() {
        let candidates = Candidates {
            texts: vec!["今日".into()],
            sub_texts: vec![String::new()],
            is_prediction: vec![false],
            ..Candidates::default()
        };
        let request = window_candidates(
            &candidates,
            "id".into(),
            true,
            TreeView::whole(Some(ConversionTree::default()), Some(0)),
        );
        assert!(request.tree.is_some());
        assert_eq!(request.active_clause_index, Some(-1));
        assert_eq!(request.active_branch_index, Some(0));
        let typing = window_candidates(&candidates, "id".into(), true, TreeView::default());
        assert!(typing.tree.is_none());
        assert_eq!(typing.active_branch_index, None);
    }

    #[test]
    fn cancelled_background_tree_never_repopulates_cache_or_preview() {
        let state = Mutex::new(PredictionState {
            request_id: "req-1".into(),
            reading: "きょう".into(),
            ..PredictionState::default()
        });
        let cache = Mutex::new(TreeCache::default());
        let preview = Mutex::new(None);
        let typed = key("きょう", "", "", "kyou");
        let normal = Candidates {
            texts: vec!["今日".into()],
            tree: Some(ConversionTree::default()),
            ..Candidates::default()
        };
        let tree = Some(ConversionTree::default());

        // Simulating clear_tree_state cancelling the request before the RPC returns.
        state.lock().unwrap().request_id.clear();
        assert!(!store_background_tree(
            &state,
            &cache,
            &preview,
            "req-1",
            typed.clone(),
            normal.clone(),
            Some(Candidates::default()),
            &tree,
        ));
        assert!(cache.lock().unwrap().get(&typed).is_none());
        assert!(preview.lock().unwrap().is_none());

        // Matching request_id commits prediction, cache, and preview atomically under the lock.
        state.lock().unwrap().request_id = "req-2".into();
        assert!(store_background_tree(
            &state,
            &cache,
            &preview,
            "req-2",
            typed.clone(),
            normal,
            Some(Candidates::default()),
            &tree,
        ));
        assert!(cache.lock().unwrap().get(&typed).is_some());
        assert!(preview.lock().unwrap().is_some());
    }
}
