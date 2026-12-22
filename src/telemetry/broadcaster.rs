use crate::telemetry::aggregator::TelemetryAggregator;
use crate::telemetry::gateway_fleet::GatewayFleet;
use crate::telemetry::reader::ReaderTelemetryState;
use crate::telemetry::reader::registry::{ReaderBeaconKey, ReaderBeaconRegistry};
use crate::telemetry::reader::ssr_renderer::{ReaderViewportIntent, ReaderViewportSubscription};
use crate::telemetry::registry::BeaconRegistry;
use crate::telemetry::ssr_renderer::{SsrPartialEngine, ViewportIntent, ViewportSubscription};
use crate::telemetry::supervisor::MqttSupervisor;
use crate::telemetry::types::MacAddress;
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;
use tokio::time::{Duration, Instant};

pub struct TelemetryBroadcaster {
    active_per_user: dashmap::DashMap<i64, AtomicUsize, ahash::RandomState>,
    active_total: AtomicUsize,
    supervisor: Arc<MqttSupervisor>,
    toast_tx: tokio::sync::broadcast::Sender<String>,
    min_tick_ms: u64,
    max_tick_ms: u64,
    max_conn_per_user: usize,
}

impl TelemetryBroadcaster {
    pub fn new(
        min_tick_ms: u64,
        max_tick_ms: u64,
        max_conn_per_user: usize,
        supervisor: Arc<MqttSupervisor>,
    ) -> Self {
        let (toast_tx, _) = tokio::sync::broadcast::channel(64);
        Self {
            active_per_user: dashmap::DashMap::with_hasher(ahash::RandomState::new()),
            active_total: AtomicUsize::new(0),
            supervisor,
            toast_tx,
            min_tick_ms: min_tick_ms.clamp(50, 1000),
            max_tick_ms: max_tick_ms.clamp(150, 2000),
            max_conn_per_user: max_conn_per_user.max(1),
        }
    }

    pub fn try_acquire_slot(&self, user_id: i64) -> bool {
        let entry = self
            .active_per_user
            .entry(user_id)
            .or_insert_with(|| AtomicUsize::new(0));
        let prev = entry.fetch_add(1, Ordering::AcqRel);
        if prev >= self.max_conn_per_user {
            entry.fetch_sub(1, Ordering::AcqRel);
            return false;
        }
        let prev_total = self.active_total.fetch_add(1, Ordering::AcqRel);
        if prev_total == 0 {
            self.supervisor.notify_web_clients(true);
        }
        true
    }

    pub fn release_slot(&self, user_id: i64) {
        if let Some(entry) = self.active_per_user.get(&user_id) {
            entry.fetch_sub(1, Ordering::AcqRel);
        }
        let prev_total = self.active_total.fetch_sub(1, Ordering::AcqRel);
        if prev_total == 1 {
            self.supervisor.notify_web_clients(false);
        }
    }

    pub fn active_client_count(&self) -> usize {
        self.active_total.load(Ordering::Acquire)
    }

    pub fn push_toast(&self, level: &str, message: &str) {
        let payload = serde_json::json!({
            "kind": "toast",
            "level": level,
            "message": message,
        })
        .to_string();
        let _ = self.toast_tx.send(payload);
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn handle_socket(
        self: Arc<Self>,
        socket: WebSocket,
        user_id: i64,
        is_admin: bool,
        fleet: Arc<GatewayFleet>,
        registry: Arc<BeaconRegistry>,
        aggregator: Arc<TelemetryAggregator>,
        supervisor: Arc<MqttSupervisor>,
        ssr: Arc<SsrPartialEngine>,
    ) {
        let sub = Arc::new(RwLock::new(ViewportSubscription::new(is_admin)));
        let sub_prod = Arc::clone(&sub);
        let reg_prod = Arc::clone(&registry);
        let pin_prod = Arc::new(PinGuard::new(Arc::clone(&registry)));
        let pin_intent = Arc::clone(&pin_prod);
        let mut prev_hashes: HashMap<&'static str, u64> = HashMap::new();

        self.run_coalesced_socket(
            socket,
            user_id,
            move || {
                let pinned = {
                    let mut w = sub_prod.write();
                    w.sync_pinned_mac(&reg_prod);
                    w.rssi_mac
                };
                pin_prod.sync(pinned);
                let guard = sub_prod.read();
                let snapshot = ssr.render_delta(
                    &guard,
                    &fleet,
                    &reg_prod,
                    &aggregator,
                    &supervisor,
                    &mut prev_hashes,
                );
                serde_json::to_string(&snapshot).ok()
            },
            move |txt| {
                if let Ok(intent) = serde_json::from_str::<ViewportIntent>(txt) {
                    let pinned = {
                        let mut w = sub.write();
                        w.apply_intent(intent);
                        w.rssi_mac
                    };
                    pin_intent.sync(pinned);
                }
            },
        )
        .await;
    }

    pub async fn handle_reader_socket(
        self: Arc<Self>,
        socket: WebSocket,
        user_id: i64,
        reader: Arc<ReaderTelemetryState>,
        broker_agg: Arc<TelemetryAggregator>,
    ) {
        let sub = Arc::new(RwLock::new(ReaderViewportSubscription::new()));
        let sub_prod = Arc::clone(&sub);
        let pin_prod = Arc::new(PinGuard::new(Arc::clone(&reader.registry)));
        let pin_intent = Arc::clone(&pin_prod);
        let mut prev_hashes: HashMap<&'static str, u64> = HashMap::new();

        self.run_coalesced_socket(
            socket,
            user_id,
            move || {
                let pinned = {
                    let mut w = sub_prod.write();
                    w.sync_pinned_beacon(&reader.registry);
                    w.chart_key
                };
                pin_prod.sync(pinned);
                let guard = sub_prod.read();
                let snapshot = reader.ssr.render_delta(
                    &guard,
                    &reader.fleet,
                    &reader.registry,
                    &reader.aggregator,
                    &broker_agg,
                    &mut prev_hashes,
                );
                serde_json::to_string(&snapshot).ok()
            },
            move |txt| {
                if let Ok(intent) = serde_json::from_str::<ReaderViewportIntent>(txt) {
                    let pinned = {
                        let mut w = sub.write();
                        w.apply_intent(intent);
                        w.chart_key
                    };
                    pin_intent.sync(pinned);
                }
            },
        )
        .await;
    }

    async fn run_coalesced_socket<R, I>(
        self: Arc<Self>,
        socket: WebSocket,
        user_id: i64,
        mut render_next: R,
        mut on_intent: I,
    ) where
        R: FnMut() -> Option<String> + Send + 'static,
        I: FnMut(&str) + Send + 'static,
    {
        let (mut ws_tx, mut ws_rx) = socket.split();
        let wake = Arc::new(Notify::new());

        // Bounded 2-slot latest-state-wins coalescing buffer prevents socket bufferbloat.
        let latest_slots = Arc::new(Mutex::new(TwoSlotBuffer::default()));
        let send_wake = Arc::clone(&wake);
        let slots_prod = Arc::clone(&latest_slots);
        let stop_notify = Arc::new(Notify::new());

        let mut toast_rx = self.toast_tx.subscribe();
        let writer_stop = Arc::clone(&stop_notify);
        let slots_cons = Arc::clone(&latest_slots);
        let min_tick_ms = self.min_tick_ms;
        let max_tick_ms = self.max_tick_ms;
        let writer_wake = Arc::new(Notify::new());
        let writer_wake_prod = Arc::clone(&writer_wake);
        let writer_handle = tokio::spawn(async move {
            let mut interval_ms = min_tick_ms;
            loop {
                tokio::select! {
                    _ = writer_stop.notified() => break,
                    Ok(toast_json) = toast_rx.recv() => {
                        if ws_tx.send(Message::Text(toast_json.into())).await.is_err() {
                            break;
                        }
                    }
                    _ = writer_wake.notified() => {
                        let next_msg = { slots_cons.lock().pop() };
                        if let Some(json_payload) = next_msg {
                            let started = Instant::now();
                            if ws_tx.send(Message::Text(json_payload.into())).await.is_err() {
                                break;
                            }
                            let send_ms = started.elapsed().as_millis() as u64;
                            interval_ms = if send_ms > 80 {
                                (interval_ms + 75).min(max_tick_ms)
                            } else {
                                min_tick_ms
                            };
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(interval_ms)) => {
                        let next_msg = { slots_cons.lock().pop() };
                        if let Some(json_payload) = next_msg {
                            let started = Instant::now();
                            if ws_tx.send(Message::Text(json_payload.into())).await.is_err() {
                                break;
                            }
                            let send_ms = started.elapsed().as_millis() as u64;
                            interval_ms = if send_ms > 80 {
                                (interval_ms + 75).min(max_tick_ms)
                            } else {
                                min_tick_ms
                            };
                        }
                    }
                }
            }
        });

        let producer_stop = Arc::clone(&stop_notify);
        let prod_handle = tokio::spawn(async move {
            loop {
                if let Some(json) = render_next() {
                    slots_prod.lock().push_latest(json);
                    writer_wake_prod.notify_one();
                }
                tokio::select! {
                    _ = producer_stop.notified() => break,
                    _ = send_wake.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(min_tick_ms)) => {}
                }
            }
        });

        while let Some(Ok(msg)) = ws_rx.next().await {
            match msg {
                Message::Text(txt) => {
                    on_intent(&txt);
                    wake.notify_one();
                }
                Message::Close(_) => break,
                _ => {}
            }
        }

        stop_notify.notify_waiters();
        let _ = prod_handle.await;
        let _ = writer_handle.await;
        self.release_slot(user_id);
    }
}

#[derive(Default)]
struct TwoSlotBuffer {
    slots: [Option<String>; 2],
    write_idx: usize,
}

impl TwoSlotBuffer {
    fn push_latest(&mut self, msg: String) {
        if self.slots[0].is_none() {
            self.slots[0] = Some(msg);
        } else if self.slots[1].is_none() {
            self.slots[1] = Some(msg);
        } else {
            self.slots[self.write_idx] = Some(msg);
            self.write_idx = 1 - self.write_idx;
        }
    }

    fn pop(&mut self) -> Option<String> {
        if let Some(m) = self.slots[0].take() {
            return Some(m);
        }
        self.slots[1].take()
    }
}

trait RawPinTarget: Send + Sync + 'static {
    type Key: Copy + Eq + Send + 'static;
    fn pin(&self, key: Self::Key);
    fn unpin(&self, key: Self::Key);
}

impl RawPinTarget for BeaconRegistry {
    type Key = MacAddress;
    fn pin(&self, key: Self::Key) {
        self.pin_raw_rssi(key);
    }
    fn unpin(&self, key: Self::Key) {
        self.unpin_raw_rssi(key);
    }
}

impl RawPinTarget for ReaderBeaconRegistry {
    type Key = ReaderBeaconKey;
    fn pin(&self, key: Self::Key) {
        self.pin_raw_rssi(key);
    }
    fn unpin(&self, key: Self::Key) {
        self.unpin_raw_rssi(key);
    }
}

struct PinGuard<T: RawPinTarget> {
    target: Arc<T>,
    current: Mutex<Option<T::Key>>,
}

impl<T: RawPinTarget> PinGuard<T> {
    fn new(target: Arc<T>) -> Self {
        Self {
            target,
            current: Mutex::new(None),
        }
    }

    fn sync(&self, next: Option<T::Key>) {
        let mut cur = self.current.lock();
        if *cur == next {
            return;
        }
        if let Some(prev) = *cur {
            self.target.unpin(prev);
        }
        if let Some(key) = next {
            self.target.pin(key);
        }
        *cur = next;
    }
}

impl<T: RawPinTarget> Drop for PinGuard<T> {
    fn drop(&mut self) {
        if let Some(prev) = self.current.lock().take() {
            self.target.unpin(prev);
        }
    }
}
