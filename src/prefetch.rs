use crate::capture::{
    CroppedImage, ScreenRect, VISION_EDGE_DEFAULT, VISION_EDGE_OCR, VISION_QUALITY_DEFAULT,
    VISION_QUALITY_OCR,
};
use crate::config::AppConfig;
use crate::http::{CancelToken, HttpClient};
use crate::ocr;
use crate::providers::{
    DeltaCallback, ProviderKind, SnipAction, SnipError, SnipInput, SnipOutput,
    resolve_provider_kind, select_provider,
};
use crate::ui::{EguiContextSlot, UiEvent, UiSender, wake_ui_now};
use base64::Engine;
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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

const SETTLE_DEBOUNCE: Duration = Duration::from_millis(120);
const STREAM_DELTA_UI_THROTTLE: Duration = Duration::from_millis(30);

#[derive(Debug, Clone)]
pub struct EncodedVisionAsset {
    pub jpeg_len: usize,
    pub b64: Arc<String>,
    pub dims: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum VisionTier {
    Default,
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
    Ready(SnipOutput),
    AttachedStreaming {
        provider_label: String,
        text_so_far: String,
    },
    Miss,
}

#[derive(Debug)]
pub enum OcrAttach {
    Ready(Result<String, String>),
    AttachedRunning,
    Miss,
}

struct OcrWaiter {
    request_id: u64,
    screen_rect: ScreenRect,
    ui_tx: Sender<UiEvent>,
    egui_slot: EguiContextSlot,
}

type OcrResult = Result<String, String>;
type ActionResult = Result<SnipOutput, SnipError>;
type SharedState = Arc<Mutex<SessionState>>;

#[derive(Clone)]
pub(crate) struct ActionSubscriber {
    pub(crate) request_id: u64,
    pub(crate) ui: UiSender,
}

enum ActionSlot {
    Running {
        provider_label: &'static str,
        accumulated: String,
        last_emit: Option<Instant>,
        subscriber: Option<ActionSubscriber>,
    },
    Ready(ActionResult),
}

struct SessionState {
    ocr_waiters: Vec<OcrWaiter>,
    ocr_watch: WatchSlot<OcrResult>,
    vision_assets: HashMap<VisionTier, EncodedVisionAsset>,
    vision_default_watch: Option<WatchSlot<Result<EncodedVisionAsset, String>>>,
    actions: HashMap<SnipAction, ActionSlot>,
}

struct ActiveSession {
    key: PrefetchKey,
    state: SharedState,
    ocr_task: Option<CancelToken>,
    vision_prep_task: Option<CancelToken>,
    action_tasks: HashMap<SnipAction, CancelToken>,
}

impl ActiveSession {
    fn new(
        key: PrefetchKey,
        crop: &Arc<CroppedImage>,
        cached_ocr: Option<OcrResult>,
        vision_assets: HashMap<VisionTier, EncodedVisionAsset>,
        prepare_vision: bool,
    ) -> Self {
        let needs_ocr = cached_ocr.is_none();
        let ocr_watch = WatchSlot::new(cached_ocr);
        let vision_watch = prepare_vision.then(|| WatchSlot::new(None));
        let state = Arc::new(Mutex::new(SessionState {
            ocr_waiters: Vec::new(),
            ocr_watch: ocr_watch.clone(),
            vision_assets,
            vision_default_watch: vision_watch.clone(),
            actions: HashMap::new(),
        }));
        let ocr_task =
            needs_ocr.then(|| spawn_ocr_task(Arc::clone(crop), Arc::clone(&state), ocr_watch));
        let vision_prep_task = vision_watch.map(|watch| {
            spawn_vision_prep_task(
                Arc::clone(crop),
                VisionTier::Default,
                Arc::clone(&state),
                watch,
            )
        });
        Self {
            key,
            state,
            ocr_task,
            vision_prep_task,
            action_tasks: HashMap::new(),
        }
    }

    fn abort_other_actions(&mut self, keep: SnipAction) {
        self.action_tasks.retain(|action, handle| {
            if *action == keep {
                return true;
            }
            handle.abort();
            false
        });
        if let Ok(mut state) = self.state.lock() {
            state
                .actions
                .retain(|action, slot| *action == keep || matches!(slot, ActionSlot::Ready(_)));
        }
    }

    fn spawn_action_task(
        &mut self,
        crop: Arc<CroppedImage>,
        action: SnipAction,
        config: &AppConfig,
        http: &HttpClient,
        subscriber: Option<ActionSubscriber>,
    ) {
        let provider = select_provider(config, action, http.clone());
        let state = Arc::clone(&self.state);
        let task = ActionTask {
            action,
            crop,
            kind: resolve_provider_kind(config, action),
            target_language: self.key.target_language.clone(),
        };
        if let Ok(mut state) = self.state.lock() {
            state.actions.insert(
                action,
                ActionSlot::Running {
                    provider_label: provider.name(),
                    accumulated: String::new(),
                    last_emit: None,
                    subscriber,
                },
            );
        }
        let cancel = CancelToken::new();
        self.action_tasks.insert(action, cancel.clone());
        std::thread::spawn(move || {
            let result = task
                .prepare_action_input(&state, &cancel)
                .and_then(|input| {
                    if cancel.is_cancelled() {
                        return Err(SnipError::ProviderFailed("request cancelled".into()));
                    }
                    let on_delta =
                        build_action_delta_callback(Arc::clone(&state), action, cancel.clone());
                    provider.process_streaming(input, on_delta, Some(&cancel))
                });
            complete_action_slot(&state, action, &cancel, result);
        });
    }
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        for handle in self
            .ocr_task
            .iter()
            .chain(self.vision_prep_task.iter())
            .chain(self.action_tasks.values())
        {
            handle.abort();
        }
    }
}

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
        self.active = None;
    }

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

    pub fn start_speculative(
        &mut self,
        crop: CroppedImage,
        doc_revision: u64,
        config: &AppConfig,
        http: &HttpClient,
    ) {
        let key = PrefetchKey {
            rect: crop.screen_rect,
            doc_revision,
            target_language: config.normalized_target_language(),
        };
        self.pending_selection = None;

        if self.active.as_ref().is_some_and(|s| s.key == key) {
            return;
        }
        self.cancel_all();

        let crop = Arc::new(crop);
        let mut session =
            ActiveSession::new(key, &crop, None, HashMap::new(), config.has_byok_key());
        if config.speculative_prefetch
            && resolve_provider_kind(config, SnipAction::Translate) == ProviderKind::Free
        {
            session.spawn_action_task(crop, SnipAction::Translate, config, http, None);
        }
        self.active = Some(session);
    }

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
        if let Some(result) = guard.ocr_watch.get() {
            return OcrAttach::Ready(result);
        }
        guard.ocr_waiters.push(OcrWaiter {
            request_id,
            screen_rect: rect,
            ui_tx,
            egui_slot,
        });
        OcrAttach::AttachedRunning
    }

    pub(crate) fn dispatch_or_attach_action(
        &mut self,
        crop: Arc<CroppedImage>,
        doc_revision: u64,
        action: SnipAction,
        config: &AppConfig,
        http: &HttpClient,
        subscriber: ActionSubscriber,
    ) -> ActionAttach {
        let key = PrefetchKey {
            rect: crop.screen_rect,
            doc_revision,
            target_language: config.normalized_target_language(),
        };

        if let Some(session) = self.active.as_mut().filter(|s| s.key == key) {
            session.abort_other_actions(action);
            if let Ok(mut state) = session.state.lock() {
                match state.actions.get_mut(&action) {
                    Some(ActionSlot::Ready(Ok(output))) => {
                        let mut out = output.clone();
                        if out.original_text.is_none() {
                            out.original_text = state.ocr_watch.ready_text();
                        }
                        return ActionAttach::Ready(out);
                    }
                    Some(ActionSlot::Running {
                        provider_label,
                        accumulated,
                        subscriber: current,
                        ..
                    }) => {
                        *current = Some(subscriber);
                        return ActionAttach::AttachedStreaming {
                            provider_label: (*provider_label).to_owned(),
                            text_so_far: accumulated.clone(),
                        };
                    }
                    Some(ActionSlot::Ready(Err(_))) | None => {}
                }
            }
            session.spawn_action_task(crop, action, config, http, Some(subscriber));
        } else {
            let (ocr, assets) = self
                .active
                .as_ref()
                .filter(|s| s.key.rect == crop.screen_rect && s.key.doc_revision == doc_revision)
                .and_then(|s| s.state.lock().ok())
                .map(|mut state| {
                    (
                        state.ocr_watch.get(),
                        std::mem::take(&mut state.vision_assets),
                    )
                })
                .unwrap_or_default();
            self.cancel_all();
            let mut session = ActiveSession::new(key, &crop, ocr, assets, false);
            session.spawn_action_task(crop, action, config, http, Some(subscriber));
            self.active = Some(session);
        }
        ActionAttach::Miss
    }
}

impl WatchSlot<OcrResult> {
    fn ready_text(&self) -> Option<String> {
        let guard = self.inner.0.lock().ok()?;
        let text = guard.as_ref()?.as_ref().ok()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

fn spawn_ocr_task(
    crop: Arc<CroppedImage>,
    state: SharedState,
    ocr_watch: WatchSlot<OcrResult>,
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

        let waiters = {
            let Ok(mut guard) = state.lock() else { return };
            ocr_watch.set(res);
            std::mem::take(&mut guard.ocr_waiters)
        };

        for waiter in waiters {
            let _ = waiter.ui_tx.send(UiEvent::OcrCopyFinished {
                request_id: waiter.request_id,
                screen_rect: waiter.screen_rect,
                result: ocr_watch.get().expect("OCR result was just published"),
            });
            wake_ui_now(&waiter.egui_slot);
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
        jpeg_len: jpeg.len(),
        b64: Arc::new(b64),
        dims: (w, h),
    })
}

fn spawn_vision_prep_task(
    crop: Arc<CroppedImage>,
    tier: VisionTier,
    state: SharedState,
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

struct ActionTask {
    crop: Arc<CroppedImage>,
    action: SnipAction,
    kind: ProviderKind,
    target_language: String,
}

impl ActionTask {
    fn prepare_action_input(
        self,
        state: &SharedState,
        cancel: &CancelToken,
    ) -> Result<SnipInput, SnipError> {
        let watch = state
            .lock()
            .map_err(|_| SnipError::OcrFailed("OCR cancelled".into()))?
            .ocr_watch
            .clone();
        match self.kind {
            ProviderKind::Free => {
                let text = watch
                    .wait(cancel)
                    .unwrap_or_else(|| Err("OCR cancelled".into()))
                    .map_err(SnipError::OcrFailed)?;
                Ok(SnipInput::from_jpeg(
                    Vec::new(),
                    Some(text),
                    self.action,
                    self.target_language,
                ))
            }
            ProviderKind::Byok(_) => {
                let asset = self.vision_asset(state, cancel)?;
                Ok(SnipInput::from_preencoded_jpeg(
                    asset.b64,
                    asset.dims,
                    asset.jpeg_len,
                    watch.ready_text(),
                    self.action,
                    self.target_language,
                ))
            }
        }
    }

    fn vision_asset(
        &self,
        state: &SharedState,
        cancel: &CancelToken,
    ) -> Result<EncodedVisionAsset, SnipError> {
        let tier = VisionTier::for_action(self.action);
        let watch = {
            let state = state
                .lock()
                .map_err(|_| SnipError::ProviderFailed("request cancelled".into()))?;
            if let Some(asset) = state.vision_assets.get(&tier) {
                return Ok(asset.clone());
            }
            if tier == VisionTier::Default {
                state.vision_default_watch.clone()
            } else {
                None
            }
        };
        if let Some(watch) = watch
            && let Some(Ok(asset)) = watch.wait(cancel)
        {
            return Ok(asset);
        }
        if cancel.is_cancelled() {
            return Err(SnipError::ProviderFailed("request cancelled".into()));
        }
        let asset =
            encode_vision_asset_blocking(&self.crop, tier).map_err(SnipError::ProviderFailed)?;
        if let Ok(mut state) = state.lock() {
            state.vision_assets.insert(tier, asset.clone());
        }
        Ok(asset)
    }
}

fn build_action_delta_callback(
    state: SharedState,
    action: SnipAction,
    cancel: CancelToken,
) -> DeltaCallback {
    Arc::new(move |chunk| {
        if chunk.is_empty() {
            return;
        }
        let (sub, event) = {
            let Ok(mut guard) = state.lock() else { return };
            if cancel.is_cancelled() {
                return;
            }
            let Some(ActionSlot::Running {
                accumulated,
                subscriber,
                provider_label,
                last_emit,
            }) = guard.actions.get_mut(&action)
            else {
                return;
            };
            accumulated.push_str(chunk);
            let now = Instant::now();
            if last_emit
                .is_some_and(|prev| now.saturating_duration_since(prev) < STREAM_DELTA_UI_THROTTLE)
            {
                return;
            }
            *last_emit = Some(now);
            let Some(sub) = subscriber else { return };
            let event = UiEvent::ProcessingDelta {
                request_id: sub.request_id,
                action,
                provider_label: (*provider_label).to_owned(),
                text: accumulated.clone(),
            };
            (sub.clone(), event)
        };
        sub.ui.send(event);
    })
}

fn complete_action_slot(
    state: &SharedState,
    action: SnipAction,
    cancel: &CancelToken,
    mut result: ActionResult,
) {
    let (sub, result) = {
        let Ok(mut guard) = state.lock() else { return };
        if cancel.is_cancelled() {
            return;
        }
        if let Ok(out) = &mut result
            && out.original_text.is_none()
        {
            out.original_text = guard.ocr_watch.ready_text();
        }
        let Some(ActionSlot::Running { subscriber, .. }) = guard.actions.get_mut(&action) else {
            return;
        };
        let delivery = subscriber.take().map(|sub| (sub, result.clone()));
        guard.actions.insert(action, ActionSlot::Ready(result));
        let Some(delivery) = delivery else { return };
        delivery
    };
    sub.ui.send(UiEvent::ProcessingFinished {
        request_id: sub.request_id,
        action,
        result,
    });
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

        let wait2 =
            mgr.observe_overlay_selection(Some((r1, 0)), "en", t0 + Duration::from_millis(50));
        assert_eq!(wait2, Some(Duration::from_millis(70)));

        let wait3 = mgr.observe_overlay_selection(Some((r1, 0)), "en", t0 + SETTLE_DEBOUNCE);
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
            speculative_prefetch: false,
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

        let deadline = Instant::now() + Duration::from_secs(3);
        while mgr.cached_vision_asset(rect, 0).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let asset = mgr
            .cached_vision_asset(rect, 0)
            .expect("cached vision asset ready");
        assert!(!asset.b64.is_empty());
        let decoded_jpeg = base64::engine::general_purpose::STANDARD
            .decode(asset.b64.as_bytes())
            .expect("valid base64");
        assert!(decoded_jpeg.starts_with(&[0xFF, 0xD8, 0xFF]));
        assert_eq!(decoded_jpeg.len(), asset.jpeg_len);
        let task = ActionTask {
            crop: Arc::new(CroppedImage {
                width: 0,
                height: 0,
                rgba: vec![],
                screen_rect: rect,
            }),
            action: SnipAction::Translate,
            kind: resolve_provider_kind(&cfg, SnipAction::Translate),
            target_language: "en".into(),
        };
        let input = task
            .prepare_action_input(&session.state, &CancelToken::new())
            .unwrap();
        assert!(input.image_bytes.is_empty());
        assert_eq!(input.image_bytes_len, Some(asset.jpeg_len));
        assert!(Arc::ptr_eq(input.image_b64.as_ref().unwrap(), &asset.b64));
    }

    #[test]
    fn streaming_takeover_ignores_cancelled_callbacks_and_caches_completion() {
        let cfg = AppConfig::default();
        let http = HttpClient::new(None).unwrap();
        let rect = ScreenRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let crop = || CroppedImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
            screen_rect: rect,
        };
        let key = PrefetchKey {
            rect,
            doc_revision: 1,
            target_language: cfg.normalized_target_language(),
        };
        let session = ActiveSession::new(
            key,
            &Arc::new(crop()),
            Some(Ok(" local ".into())),
            HashMap::new(),
            false,
        );
        let state = Arc::clone(&session.state);
        let action = SnipAction::Translate;
        state.lock().unwrap().actions.insert(
            action,
            ActionSlot::Running {
                provider_label: "Test",
                accumulated: "first".into(),
                last_emit: None,
                subscriber: None,
            },
        );
        let mut mgr = PrefetchManager {
            active: Some(session),
            pending_selection: None,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let slot = Arc::new(std::sync::OnceLock::new());
        let attach = mgr.dispatch_or_attach_action(
            Arc::new(crop()),
            1,
            action,
            &cfg,
            &http,
            ActionSubscriber {
                request_id: 7,
                ui: UiSender::new(tx.clone(), slot.clone()),
            },
        );
        assert!(
            matches!(attach, ActionAttach::AttachedStreaming { text_so_far, .. } if text_so_far == "first")
        );

        let old = CancelToken::new();
        let stale = build_action_delta_callback(Arc::clone(&state), action, old.clone());
        old.abort();
        stale("stale");
        complete_action_slot(&state, action, &old, Err(SnipError::NoTextDetected));
        assert!(rx.try_recv().is_err());
        let live = CancelToken::new();
        let emit = build_action_delta_callback(Arc::clone(&state), action, live.clone());
        emit(" second");
        assert!(
            matches!(rx.try_recv().unwrap(), UiEvent::ProcessingDelta { request_id: 7, text, .. } if text == "first second")
        );
        complete_action_slot(
            &state,
            action,
            &live,
            Ok(SnipOutput {
                primary_text: "first second".into(),
                original_text: None,
                detected_language: None,
                provider_label: "Test".into(),
                warning: None,
                is_markdown: false,
            }),
        );
        let UiEvent::ProcessingFinished {
            request_id: 7,
            result: Ok(out),
            ..
        } = rx.try_recv().unwrap()
        else {
            panic!("expected completed action")
        };
        assert_eq!(out.original_text.as_deref(), Some("local"));
        let cached = mgr.dispatch_or_attach_action(
            Arc::new(crop()),
            1,
            action,
            &cfg,
            &http,
            ActionSubscriber {
                request_id: 8,
                ui: UiSender::new(tx, slot),
            },
        );
        assert!(matches!(cached, ActionAttach::Ready(hit) if hit == out));
    }
}
