use crate::capture::{
    CroppedImage, ScreenRect, VISION_EDGE_DEFAULT, VISION_EDGE_OCR, VISION_QUALITY_DEFAULT,
    VISION_QUALITY_OCR,
};
use crate::config::AppConfig;
use crate::http::{CancelToken, HttpClient};
use crate::ocr;
use crate::providers::{
    resolve_provider_kind, select_provider, ProviderKind, SnipAction, SnipError, SnipInput,
    SnipOutput,
};
use crate::ui::{wake_ui, EguiContextSlot, UiEvent};
use base64::Engine;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Pure-std single-assignment broadcast slot replacing `tokio::sync::watch`.
#[derive(Clone)]
struct WatchSlot<T> {
    inner: Arc<(Mutex<Option<T>>, Condvar)>,
}

impl<T: Clone> WatchSlot<T> {
    fn new(initial: Option<T>) -> Self {
        Self {
            inner: Arc::new((Mutex::new(initial), Condvar::new())),
        }
    }

    fn set(&self, val: T) {
        if let Ok(mut guard) = self.inner.0.lock() {
            *guard = Some(val);
            self.inner.1.notify_all();
        }
    }

    fn get(&self) -> Option<T> {
        self.inner.0.lock().ok().and_then(|g| g.clone())
    }

    fn wait(&self, cancel: &CancelToken) -> Option<T> {
        let Ok(mut guard) = self.inner.0.lock() else {
            return None;
        };
        while guard.is_none() {
            if cancel.is_cancelled() {
                return None;
            }
            let Ok((g, _)) = self.inner.1.wait_timeout(guard, Duration::from_millis(25)) else {
                return None;
            };
            guard = g;
        }
        guard.clone()
    }
}

/// Delay after mouse-up before speculative local prep starts so micro-adjustments don't waste work.
const SETTLE_DEBOUNCE: Duration = Duration::from_millis(120);
/// Minimum interval between streaming UI repaint events after the first token (always 0ms).
const STREAM_DELTA_UI_THROTTLE: Duration = Duration::from_millis(30);

#[derive(Debug, Clone)]
pub struct EncodedVisionAsset {
    pub jpeg: Arc<Vec<u8>>,
    pub b64: Arc<String>,
    pub dims: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum VisionTier {
    /// 1024px Q80 — fast prefill for Translate & ExplainCode.
    Default,
    /// 1280px Q82 — extra detail for dense verbatim AI OCR.
    Ocr,
}

impl VisionTier {
    fn for_action(action: SnipAction) -> Self {
        match action {
            SnipAction::Ocr => Self::Ocr,
            SnipAction::Translate | SnipAction::ExplainCode => Self::Default,
        }
    }

    fn params(self) -> (u32, u8) {
        match self {
            Self::Default => (VISION_EDGE_DEFAULT, VISION_QUALITY_DEFAULT),
            Self::Ocr => (VISION_EDGE_OCR, VISION_QUALITY_OCR),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrefetchKey {
    pub rect: ScreenRect,
    pub doc_revision: u64,
    pub target_language: String,
}

#[derive(Debug)]
pub enum ActionAttach {
    /// Cached successful result ready immediately (0ms).
    Ready(SnipOutput),
    /// Already in flight; subscriber attached so future deltas + completion flow to `ui_tx`.
    AttachedStreaming {
        provider_label: String,
        text_so_far: String,
    },
    /// Not started yet or speculative run failed; caller should start a fresh live request.
    Miss,
}

#[derive(Debug)]
pub enum OcrAttach {
    /// Precomputed local OCR ready immediately (0ms).
    Ready(Result<String, String>),
    /// Already running; waiter attached so completion fires `UiEvent::OcrCopyFinished`.
    AttachedRunning,
    /// Not started yet; caller should start a fresh OCR run.
    Miss,
}

struct OcrWaiter {
    request_id: u64,
    screen_rect: ScreenRect,
    ui_tx: Sender<UiEvent>,
    egui_slot: EguiContextSlot,
}

enum OcrSlot {
    Running { waiters: Vec<OcrWaiter> },
    Ready(Result<String, String>),
}

struct ActionSubscriber {
    request_id: u64,
    action: SnipAction,
    ui_tx: Sender<UiEvent>,
    egui_slot: EguiContextSlot,
}

enum ActionSlot {
    Running {
        provider_label: String,
        accumulated: String,
        subscriber: Option<ActionSubscriber>,
    },
    Ready(Result<SnipOutput, SnipError>),
}

struct SessionState {
    ocr: Option<OcrSlot>,
    ocr_watch: WatchSlot<Result<String, String>>,
    vision_assets: HashMap<VisionTier, EncodedVisionAsset>,
    vision_default_watch: Option<WatchSlot<Result<EncodedVisionAsset, String>>>,
    actions: HashMap<SnipAction, ActionSlot>,
}

struct ActiveSession {
    key: PrefetchKey,
    state: Arc<Mutex<SessionState>>,
    ocr_task: Option<CancelToken>,
    vision_prep_task: Option<CancelToken>,
    action_tasks: HashMap<SnipAction, CancelToken>,
}

impl ActiveSession {
    fn abort_all(&mut self) {
        if let Some(handle) = self.ocr_task.take() {
            handle.abort();
        }
        if let Some(handle) = self.vision_prep_task.take() {
            handle.abort();
        }
        for (_, handle) in self.action_tasks.drain() {
            handle.abort();
        }
    }

    /// Aborts any other in-flight action tasks so the user's clicked action never competes
    /// with unused speculative or previously-selected requests on the same AI gateway.
    fn abort_other_actions(&mut self, keep: SnipAction) {
        let to_abort: Vec<SnipAction> = self
            .action_tasks
            .keys()
            .copied()
            .filter(|&act| act != keep)
            .collect();
        if to_abort.is_empty() {
            return;
        }
        for act in &to_abort {
            if let Some(handle) = self.action_tasks.remove(act) {
                handle.abort();
            }
        }
        if let Ok(mut guard) = self.state.lock() {
            for act in to_abort {
                // Keep completed Ok results cached in case the user switches back; clear aborted Running slots.
                if matches!(guard.actions.get(&act), Some(ActionSlot::Running { .. })) {
                    guard.actions.remove(&act);
                }
            }
        }
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.abort_all();
    }
}

/// Manages debounced background prefetching during selection settle + live-stream joining +
/// instant per-region caching for `OCR`, `Translate`, and `Explain Code`.
pub struct PrefetchManager {
    pending_selection: Option<(PrefetchKey, Instant)>,
    active: Option<ActiveSession>,
}

impl Default for PrefetchManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PrefetchManager {
    pub fn new() -> Self {
        Self {
            pending_selection: None,
            active: None,
        }
    }

    /// Observes the overlay's current settled selection `(rect, doc_revision)`.
    /// Returns `true` when the selection has been steady long enough (`SETTLE_DEBOUNCE`)
    /// and needs `start_speculative(...)` called with a fresh crop.
    pub fn observe_overlay_selection(
        &mut self,
        settled: Option<(ScreenRect, u64)>,
        target_language: &str,
        now: Instant,
    ) -> Option<Duration> {
        let Some((rect, doc_revision)) = settled else {
            self.pending_selection = None;
            if self.active.is_some() {
                self.cancel_all();
            }
            return None;
        };

        let key = PrefetchKey {
            rect,
            doc_revision,
            target_language: target_language.to_string(),
        };

        if self.active.as_ref().is_some_and(|s| s.key == key) {
            self.pending_selection = None;
            return None;
        }

        if self.active.is_some() {
            self.cancel_all();
        }

        match &self.pending_selection {
            Some((pending_key, since)) if *pending_key == key => {
                let elapsed = now.saturating_duration_since(*since);
                if elapsed >= SETTLE_DEBOUNCE {
                    Some(Duration::ZERO)
                } else {
                    Some(SETTLE_DEBOUNCE - elapsed)
                }
            }
            _ => {
                self.pending_selection = Some((key, now));
                Some(SETTLE_DEBOUNCE)
            }
        }
    }

    pub fn cancel_all(&mut self) {
        self.pending_selection = None;
        if let Some(mut session) = self.active.take() {
            session.abort_all();
        }
    }

    /// Returns the cached pre-encoded `(jpeg, base64, dims)` for the active crop if available,
    /// allowing follow-up Explain queries to skip JPEG + base64 re-encoding (0ms prep).
    pub fn cached_vision_asset(
        &self,
        rect: ScreenRect,
        doc_revision: u64,
    ) -> Option<EncodedVisionAsset> {
        let session = self.active.as_ref()?;
        if session.key.rect != rect || session.key.doc_revision != doc_revision {
            return None;
        }
        let guard = session.state.lock().ok()?;
        guard
            .vision_assets
            .get(&VisionTier::Default)
            .or_else(|| guard.vision_assets.get(&VisionTier::Ocr))
            .cloned()
    }

    /// Starts speculative background prep for a settled crop:
    /// 1) Always starts local direct-RGBA Windows OCR (100% offline).
    /// 2) In BYOK mode, pre-encodes the vision JPEG + base64 locally on CPU (0 network calls,
    ///    eliminating 2-3x gateway contention from firing speculative LLM requests before click).
    /// 3) In Free mode with `config.speculative_prefetch`, prefetches lightweight text-only
    ///    Google Translate once local OCR completes.
    pub fn start_speculative(
        &mut self,
        crop: CroppedImage,
        doc_revision: u64,
        config: &AppConfig,
        http: &HttpClient,
    ) {
        let target_language = config.normalized_target_language();
        let key = PrefetchKey {
            rect: crop.screen_rect,
            doc_revision,
            target_language: target_language.clone(),
        };
        self.pending_selection = None;

        if self.active.as_ref().is_some_and(|s| s.key == key) {
            return;
        }
        self.cancel_all();

        let ocr_watch = WatchSlot::new(None);
        let preencode_vision = config.has_byok_key();
        let vision_watch = preencode_vision.then(|| WatchSlot::new(None));

        let state = Arc::new(Mutex::new(SessionState {
            ocr: Some(OcrSlot::Running {
                waiters: Vec::new(),
            }),
            ocr_watch: ocr_watch.clone(),
            vision_assets: HashMap::new(),
            vision_default_watch: vision_watch.clone(),
            actions: HashMap::new(),
        }));

        let crop_arc = Arc::new(crop);
        let ocr_task = Some(spawn_ocr_task(
            Arc::clone(&crop_arc),
            Arc::clone(&state),
            ocr_watch,
        ));
        let vision_prep_task = vision_watch.map(|slot| {
            spawn_vision_prep_task(
                Arc::clone(&crop_arc),
                VisionTier::Default,
                Arc::clone(&state),
                slot,
            )
        });

        let mut action_tasks = HashMap::new();
        if config.speculative_prefetch
            && resolve_provider_kind(config, SnipAction::Translate) == ProviderKind::Free
        {
            let translate_handle = spawn_action_task(
                Arc::clone(&crop_arc),
                SnipAction::Translate,
                config.clone(),
                http.clone(),
                Arc::clone(&state),
                None,
            );
            action_tasks.insert(SnipAction::Translate, translate_handle);
        }

        self.active = Some(ActiveSession {
            key,
            state,
            ocr_task,
            vision_prep_task,
            action_tasks,
        });
    }

    /// Tries to satisfy an `OCR` click from the active prefetched session (0ms if ready,
    /// or attaches to the already-running OCR task without starting a second one).
    pub fn attach_or_take_ocr(
        &mut self,
        rect: ScreenRect,
        doc_revision: u64,
        request_id: u64,
        ui_tx: Sender<UiEvent>,
        egui_slot: EguiContextSlot,
    ) -> OcrAttach {
        let Some(session) = self.active.as_ref() else {
            return OcrAttach::Miss;
        };
        if session.key.rect != rect || session.key.doc_revision != doc_revision {
            return OcrAttach::Miss;
        }
        let Ok(mut guard) = session.state.lock() else {
            return OcrAttach::Miss;
        };
        match guard.ocr.as_mut() {
            Some(OcrSlot::Ready(res)) => OcrAttach::Ready(res.clone()),
            Some(OcrSlot::Running { waiters }) => {
                waiters.push(OcrWaiter {
                    request_id,
                    screen_rect: rect,
                    ui_tx,
                    egui_slot,
                });
                OcrAttach::AttachedRunning
            }
            None => OcrAttach::Miss,
        }
    }

    /// Starts or attaches to an action (`Translate` / `ExplainCode`) for the given crop.
    /// - If cached `Ok(output)` exists for `(rect, doc_revision, target_language)` -> `Ready` (0ms).
    /// - If already streaming in flight -> `AttachedStreaming` (live takeover with accumulated text).
    /// - Otherwise -> launches a fresh streaming task (reusing cached OCR + vision JPEG if same crop).
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_or_attach_action(
        &mut self,
        crop: CroppedImage,
        doc_revision: u64,
        action: SnipAction,
        config: &AppConfig,
        http: &HttpClient,
        request_id: u64,
        ui_tx: Sender<UiEvent>,
        egui_slot: EguiContextSlot,
    ) -> ActionAttach {
        let target_language = config.normalized_target_language();
        let key = PrefetchKey {
            rect: crop.screen_rect,
            doc_revision,
            target_language: target_language.clone(),
        };

        let matches_active = self.active.as_ref().is_some_and(|s| s.key == key);
        if matches_active {
            let session = self.active.as_mut().expect("checked");
            session.abort_other_actions(action);
            if let Ok(mut guard) = session.state.lock() {
                match guard.actions.get_mut(&action) {
                    Some(ActionSlot::Ready(Ok(output))) => {
                        let mut out = output.clone();
                        if out.original_text.is_none()
                            && let Some(OcrSlot::Ready(Ok(ref ocr_text))) = guard.ocr
                        {
                            let trimmed = ocr_text.trim();
                            if !trimmed.is_empty() {
                                out.original_text = Some(trimmed.to_string());
                            }
                        }
                        return ActionAttach::Ready(out);
                    }
                    Some(ActionSlot::Running {
                        provider_label,
                        accumulated,
                        subscriber,
                    }) => {
                        *subscriber = Some(ActionSubscriber {
                            request_id,
                            action,
                            ui_tx,
                            egui_slot,
                        });
                        return ActionAttach::AttachedStreaming {
                            provider_label: provider_label.clone(),
                            text_so_far: accumulated.clone(),
                        };
                    }
                    Some(ActionSlot::Ready(Err(_))) | None => {}
                }
            }

            let state = Arc::clone(&session.state);
            let subscriber = ActionSubscriber {
                request_id,
                action,
                ui_tx,
                egui_slot,
            };
            let handle = spawn_action_task(
                Arc::new(crop),
                action,
                config.clone(),
                http.clone(),
                state,
                Some(subscriber),
            );
            session.action_tasks.insert(action, handle);
            return ActionAttach::Miss;
        }

        let preserved = self.active.as_ref().and_then(|s| {
            if s.key.rect == rect_of(&crop) && s.key.doc_revision == doc_revision {
                s.state.lock().ok().map(|g| {
                    let ocr_ready = match &g.ocr {
                        Some(OcrSlot::Ready(res)) => Some(res.clone()),
                        _ => None,
                    };
                    (ocr_ready, g.vision_assets.clone())
                })
            } else {
                None
            }
        });

        self.cancel_all();

        let ocr_watch = WatchSlot::new(
            preserved
                .as_ref()
                .and_then(|(ocr_ready, _)| ocr_ready.clone()),
        );
        let initial_ocr_slot = preserved
            .as_ref()
            .and_then(|(ocr_ready, _)| ocr_ready.clone())
            .map(OcrSlot::Ready);
        let initial_assets = preserved.map(|(_, assets)| assets).unwrap_or_default();

        let needs_ocr_spawn = initial_ocr_slot.is_none();
        let state = Arc::new(Mutex::new(SessionState {
            ocr: Some(initial_ocr_slot.unwrap_or(OcrSlot::Running {
                waiters: Vec::new(),
            })),
            ocr_watch: ocr_watch.clone(),
            vision_assets: initial_assets,
            vision_default_watch: None,
            actions: HashMap::new(),
        }));

        let crop_arc = Arc::new(crop);
        let ocr_task = if needs_ocr_spawn {
            Some(spawn_ocr_task(
                Arc::clone(&crop_arc),
                Arc::clone(&state),
                ocr_watch,
            ))
        } else {
            None
        };

        let subscriber = ActionSubscriber {
            request_id,
            action,
            ui_tx,
            egui_slot,
        };
        let mut action_tasks = HashMap::new();
        action_tasks.insert(
            action,
            spawn_action_task(
                Arc::clone(&crop_arc),
                action,
                config.clone(),
                http.clone(),
                Arc::clone(&state),
                Some(subscriber),
            ),
        );

        self.active = Some(ActiveSession {
            key,
            state,
            ocr_task,
            vision_prep_task: None,
            action_tasks,
        });
        ActionAttach::Miss
    }
}

fn rect_of(crop: &CroppedImage) -> ScreenRect {
    crop.screen_rect
}

fn spawn_ocr_task(
    crop: Arc<CroppedImage>,
    state: Arc<Mutex<SessionState>>,
    ocr_watch: WatchSlot<Result<String, String>>,
) -> CancelToken {
    let cancel = CancelToken::new();
    let cancel_bg = cancel.clone();
    std::thread::spawn(move || {
        if cancel_bg.is_cancelled() {
            return;
        }
        let res = ocr::extract_text_from_rgba(crop.width, crop.height, &crop.rgba)
            .map_err(|e| e.to_string());
        if cancel_bg.is_cancelled() {
            return;
        }

        ocr_watch.set(res.clone());

        let waiters = {
            if let Ok(mut guard) = state.lock() {
                let prev = guard.ocr.replace(OcrSlot::Ready(res.clone()));
                match prev {
                    Some(OcrSlot::Running { waiters }) => waiters,
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            }
        };

        for waiter in waiters {
            let _ = waiter.ui_tx.send(UiEvent::OcrCopyFinished {
                request_id: waiter.request_id,
                screen_rect: waiter.screen_rect,
                result: res.clone(),
            });
            wake_ui(&waiter.egui_slot);
        }
    });
    cancel
}

fn encode_vision_asset_blocking(
    crop: &CroppedImage,
    tier: VisionTier,
) -> Result<EncodedVisionAsset, String> {
    let (max_edge, quality) = tier.params();
    let (jpeg, w, h) = crop
        .encode_vision_jpeg_sized(max_edge, quality)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
    Ok(EncodedVisionAsset {
        jpeg: Arc::new(jpeg),
        b64: Arc::new(b64),
        dims: (w, h),
    })
}

fn spawn_vision_prep_task(
    crop: Arc<CroppedImage>,
    tier: VisionTier,
    state: Arc<Mutex<SessionState>>,
    watch: WatchSlot<Result<EncodedVisionAsset, String>>,
) -> CancelToken {
    let cancel = CancelToken::new();
    let cancel_bg = cancel.clone();
    std::thread::spawn(move || {
        if cancel_bg.is_cancelled() {
            return;
        }
        let res = encode_vision_asset_blocking(&crop, tier);
        if cancel_bg.is_cancelled() {
            return;
        }
        if let Ok(ref asset) = res
            && let Ok(mut guard) = state.lock()
        {
            guard.vision_assets.insert(tier, asset.clone());
        }
        watch.set(res);
    });
    cancel
}

#[allow(clippy::too_many_arguments)]
fn spawn_action_task(
    crop: Arc<CroppedImage>,
    action: SnipAction,
    config: AppConfig,
    http: HttpClient,
    state: Arc<Mutex<SessionState>>,
    initial_subscriber: Option<ActionSubscriber>,
) -> CancelToken {
    let provider = select_provider(&config, action, http);
    let provider_kind = resolve_provider_kind(&config, action);
    let provider_label = provider.name().to_string();
    let target_language = config.normalized_target_language();

    if let Ok(mut guard) = state.lock() {
        guard.actions.insert(
            action,
            ActionSlot::Running {
                provider_label: provider_label.clone(),
                accumulated: String::new(),
                subscriber: initial_subscriber,
            },
        );
    }

    let cancel = CancelToken::new();
    let cancel_bg = cancel.clone();
    std::thread::spawn(move || {
        let (input_res, ocr_watch_opt) = match provider_kind {
            ProviderKind::Free => {
                let watch = {
                    let Ok(guard) = state.lock() else {
                        return;
                    };
                    guard.ocr_watch.clone()
                };
                let ocr_result = watch
                    .wait(&cancel_bg)
                    .unwrap_or_else(|| Err("OCR cancelled".to_string()));
                let inp = match ocr_result {
                    Ok(text) => Ok(SnipInput::from_jpeg(
                        Vec::new(),
                        Some(text),
                        action,
                        target_language,
                    )),
                    Err(err) => Err(SnipError::OcrFailed(err)),
                };
                (inp, None)
            }
            ProviderKind::Byok(_) => {
                let tier = VisionTier::for_action(action);
                let (cached_asset, prep_watch) = state
                    .lock()
                    .ok()
                    .map(|g| {
                        let cached = g.vision_assets.get(&tier).cloned();
                        let w = if tier == VisionTier::Default && cached.is_none() {
                            g.vision_default_watch.clone()
                        } else {
                            None
                        };
                        (cached, w)
                    })
                    .unwrap_or((None, None));

                let asset_res = if let Some(existing) = cached_asset {
                    Ok(existing)
                } else if let Some(watch) = prep_watch {
                    match watch.wait(&cancel_bg) {
                        Some(Ok(asset)) => Ok(asset),
                        _ if cancel_bg.is_cancelled() => {
                            Err(SnipError::ProviderFailed("request cancelled".to_string()))
                        }
                        _ => encode_vision_asset_blocking(&crop, tier)
                            .map_err(SnipError::ProviderFailed),
                    }
                } else {
                    let encoded =
                        encode_vision_asset_blocking(&crop, tier).map_err(SnipError::ProviderFailed);
                    if let Ok(ref asset) = encoded
                        && let Ok(mut guard) = state.lock()
                    {
                        guard.vision_assets.insert(tier, asset.clone());
                    }
                    encoded
                };

                let precomputed_ocr = state.lock().ok().and_then(|g| match &g.ocr {
                    Some(OcrSlot::Ready(Ok(text))) if !text.trim().is_empty() => {
                        Some(text.trim().to_string())
                    }
                    _ => None,
                });
                let ow = state.lock().ok().map(|g| g.ocr_watch.clone());

                let inp = asset_res.map(|asset| {
                    SnipInput::from_jpeg(
                        asset.jpeg.as_ref().clone(),
                        precomputed_ocr,
                        action,
                        target_language,
                    )
                    .with_preencoded_b64(asset.b64, asset.dims)
                });
                (inp, ow)
            }
        };

        if cancel_bg.is_cancelled() {
            return;
        }

        let result = match input_res {
            Ok(input) => {
                let state_delta = Arc::clone(&state);
                let label_delta = provider_label.clone();
                let last_emit = Arc::new(Mutex::new(None::<Instant>));
                let on_delta = Arc::new(move |chunk: &str| {
                    if chunk.is_empty() {
                        return;
                    }
                    let should_emit = if let Ok(mut gate) = last_emit.lock() {
                        let now = Instant::now();
                        match *gate {
                            None => {
                                *gate = Some(now);
                                true
                            }
                            Some(prev)
                                if now.saturating_duration_since(prev)
                                    >= STREAM_DELTA_UI_THROTTLE =>
                            {
                                *gate = Some(now);
                                true
                            }
                            Some(_) => false,
                        }
                    } else {
                        true
                    };

                    let notify = if let Ok(mut guard) = state_delta.lock() {
                        if let Some(ActionSlot::Running {
                            accumulated,
                            subscriber,
                            ..
                        }) = guard.actions.get_mut(&action)
                        {
                            accumulated.push_str(chunk);
                            if should_emit {
                                subscriber.as_ref().map(|sub| {
                                    (
                                        sub.request_id,
                                        sub.action,
                                        sub.ui_tx.clone(),
                                        Arc::clone(&sub.egui_slot),
                                        accumulated.clone(),
                                    )
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    if let Some((request_id, act, tx, slot, full_so_far)) = notify {
                        let _ = tx.send(UiEvent::ProcessingDelta {
                            request_id,
                            action: act,
                            provider_label: label_delta.clone(),
                            text: full_so_far,
                        });
                        wake_ui(&slot);
                    }
                });

                let mut res = provider.process_streaming(input, on_delta, Some(&cancel_bg));

                if let Ok(ref mut out) = res
                    && out.original_text.is_none()
                    && let Some(ow) = ocr_watch_opt
                    && let Some(Ok(text)) = ow.get()
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        out.original_text = Some(trimmed.to_string());
                    }
                }
                res
            }
            Err(err) => Err(err),
        };

        if cancel_bg.is_cancelled() {
            return;
        }

        let subscriber = if let Ok(mut guard) = state.lock() {
            let prev = guard.actions.insert(action, ActionSlot::Ready(result.clone()));
            match prev {
                Some(ActionSlot::Running { subscriber, .. }) => subscriber,
                _ => None,
            }
        } else {
            None
        };

        if let Some(sub) = subscriber {
            let _ = sub.ui_tx.send(UiEvent::ProcessingFinished {
                request_id: sub.request_id,
                action: sub.action,
                result,
            });
            wake_ui(&sub.egui_slot);
        }
    });
    cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observe_overlay_selection_debounces_and_cancels_on_change() {
        let mut mgr = PrefetchManager::new();
        let t0 = Instant::now();
        let r1 = ScreenRect {
            x: 10,
            y: 20,
            width: 300,
            height: 120,
        };

        let wait1 = mgr.observe_overlay_selection(Some((r1, 0)), "en", t0);
        assert_eq!(wait1, Some(SETTLE_DEBOUNCE));

        let wait2 = mgr.observe_overlay_selection(
            Some((r1, 0)),
            "en",
            t0 + Duration::from_millis(50),
        );
        assert_eq!(wait2, Some(Duration::from_millis(70)));

        let wait3 = mgr.observe_overlay_selection(
            Some((r1, 0)),
            "en",
            t0 + SETTLE_DEBOUNCE,
        );
        assert_eq!(wait3, Some(Duration::ZERO));

        let wait4 = mgr.observe_overlay_selection(
            Some((r1, 1)),
            "en",
            t0 + SETTLE_DEBOUNCE + Duration::from_millis(10),
        );
        assert_eq!(wait4, Some(SETTLE_DEBOUNCE));

        assert_eq!(
            mgr.observe_overlay_selection(None, "en", t0 + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn speculative_ocr_prefetch_populates_instant_ready_result() {
        let png = crate::ocr::tests::render_text_png("Instant Prefetch", 460, 120);
        let decoded = image::load_from_memory(&png).expect("decode").to_rgba8();
        let rect = ScreenRect {
            x: 0,
            y: 0,
            width: decoded.width() as i32,
            height: decoded.height() as i32,
        };
        let crop = CroppedImage {
            width: decoded.width(),
            height: decoded.height(),
            rgba: decoded.into_raw(),
            screen_rect: rect,
        };

        let cfg = AppConfig {
            speculative_prefetch: false, // test offline local OCR prefetch only
            ..Default::default()
        };
        let http = HttpClient::new(None).expect("http");

        let mut mgr = PrefetchManager::new();
        mgr.start_speculative(crop, 0, &cfg, &http);

        let (tx, rx) = std::sync::mpsc::channel();
        let slot = Arc::new(std::sync::OnceLock::new());

        let text = match mgr.attach_or_take_ocr(rect, 0, 1, tx, slot) {
            OcrAttach::Ready(res) => res.expect("ocr ok"),
            OcrAttach::AttachedRunning => match rx
                .recv_timeout(Duration::from_secs(10))
                .expect("waiter event")
            {
                UiEvent::OcrCopyFinished { result, .. } => result.expect("ocr ok"),
                other => panic!("unexpected event: {other:?}"),
            },
            OcrAttach::Miss => panic!("expected hit on active speculative session"),
        };

        let lowered = text.to_ascii_lowercase();
        assert!(
            lowered.contains("instant") && lowered.contains("prefetch"),
            "expected OCR text, got: {text:?}"
        );

        let (tx2, _rx2) = std::sync::mpsc::channel();
        let slot2 = Arc::new(std::sync::OnceLock::new());
        assert!(matches!(
            mgr.attach_or_take_ocr(rect, 0, 2, tx2, slot2),
            OcrAttach::Ready(Ok(_))
        ));
    }

    #[test]
    fn byok_speculative_prep_preencodes_vision_without_launching_competing_ai_calls() {
        let png = crate::ocr::tests::render_text_png("Zero Contention", 460, 120);
        let decoded = image::load_from_memory(&png).expect("decode").to_rgba8();
        let rect = ScreenRect {
            x: 0,
            y: 0,
            width: decoded.width() as i32,
            height: decoded.height() as i32,
        };
        let crop = CroppedImage {
            width: decoded.width(),
            height: decoded.height(),
            rgba: decoded.into_raw(),
            screen_rect: rect,
        };

        let mut cfg = AppConfig {
            speculative_prefetch: true,
            mode: crate::config::ProviderMode::Byok,
            ..Default::default()
        };
        cfg.ai_provider.api_key = "test-key".to_string();
        cfg.ai_provider.base_url = Some("http://127.0.0.1:1/v1".to_string());

        let http = HttpClient::new(None).expect("http");
        let mut mgr = PrefetchManager::new();
        mgr.start_speculative(crop, 0, &cfg, &http);

        let session = mgr.active.as_ref().expect("active session");
        assert!(
            session.action_tasks.is_empty(),
            "BYOK speculative prep must not fire competing upstream LLM calls before user clicks"
        );
        assert!(session.vision_prep_task.is_some());

        // Wait briefly for local JPEG+base64 prep to populate cache
        let deadline = Instant::now() + Duration::from_secs(3);
        while mgr.cached_vision_asset(rect, 0).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let asset = mgr
            .cached_vision_asset(rect, 0)
            .expect("cached vision asset ready");
        assert!(asset.jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert!(!asset.b64.is_empty());
    }
}
