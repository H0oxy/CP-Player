//! A lease transfers both streams together. Only the engine's next Playback
//! can claim it. An idle callback emits silence and owns no playback state.
use super::*;

const IDLE: Duration = Duration::from_secs(3);
const STALE: Duration = Duration::from_secs(1);

struct Route {
    active: Option<Playback>,
    reusable: bool,
    seen: [Option<Instant>; 2],
}

impl Route {
    fn attach(&mut self, playback: &Playback, mirror: bool) -> bool {
        if self.active.is_some()
            || !self.reusable
            || self.seen[..=usize::from(mirror)]
                .iter()
                .any(|t| t.is_none_or(|t| t.elapsed() >= STALE))
        {
            return false;
        }
        if mirror {
            playback.buffers.lock().mirror = Some(VecDeque::with_capacity(MAX_LAG));
        }
        self.active = Some(playback.clone());
        true
    }

    fn render(&mut self, out: &mut [i16], mirror: bool, timestamp: OutputStreamTimestamp) {
        self.seen[usize::from(mirror)] = Some(Instant::now());
        if let Some(playback) = &self.active {
            playback.render_output(out, mirror, timestamp);
        } else {
            out.fill(0);
        }
    }

    fn error(&mut self, mirror: bool, error: cpal::Error) {
        if matches!(error.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
            return;
        }
        // A system default change invalidates the device choice on the next
        // open but does not itself mean this track has failed.
        self.reusable = false;
        if error.kind() == ErrorKind::DeviceChanged {
            return;
        }
        if let Some(playback) = &self.active {
            let mut buf = playback.buffers.lock();
            if mirror {
                buf.mirror = None;
                buf.pending[1] = None;
                buf.warning = Some(crate::tr!(
                    "Устройство на стрим отключилось: {error}",
                    "Stream output disconnected: {error}"
                ));
            } else {
                buf.failure = Some(error.to_string());
            }
            playback.consumed.notify_one();
        }
    }
}

pub(super) struct Devices {
    own: String,
    stream: String,
    route: Arc<Mutex<Route>>,
    _streams: Vec<Stream>,
}

impl Devices {
    // Both callbacks take this lock. The route switches between two complete
    // blocks without closing the device or dropping an already queued mirror.
    pub(super) fn transition(
        &self,
        current: &Playback,
        next: &Playback,
        swap: impl FnOnce(&mut Buffers, &mut Buffers) -> bool,
    ) -> bool {
        let mut route = self.route.lock();
        if !route.reusable
            || !route
                .active
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.buffers, &current.buffers))
        {
            return false;
        }
        if !swap(&mut current.buffers.lock(), &mut next.buffers.lock()) {
            return false;
        }
        route.active = Some(next.clone());
        true
    }

    fn checkout(playback: &Playback, own: &str, stream: &str) -> Option<Arc<Self>> {
        let idle = playback.idle.as_ref()?;
        let devices = std::mem::take(&mut *idle.lock()).upgrade()?;
        if devices.own != own
            || devices.stream != stream
            || !devices.route.lock().attach(
                playback,
                !stream.is_empty() && stream != crate::bridge::AUDIO,
            )
        {
            return None;
        }
        Some(devices)
    }

    pub(super) fn open(
        playback: &Playback,
        own: &str,
        stream: &str,
        notice: &impl Fn(String),
    ) -> Result<Arc<Self>> {
        let cable = stream == crate::bridge::AUDIO;
        if cable {
            // A new playback gets a fresh stream cursor. It cannot inherit a
            // hardware mirror or count frames still waiting for the OBS mixer.
            let tx = crate::bridge::Sender::open();
            if tx.is_none() {
                let msg = crate::i18n::text(
                    "Нет связи с источником музыки в OBS",
                    "Cannot connect to the music source in OBS",
                );
                if playback.buffers.lock().stream_required {
                    bail!(StreamUnavailable(msg.into()))
                }
                notice(msg.into());
            }
            let mut buffers = playback.buffers.lock();
            buffers.reconnect_bridge = tx.is_none();
            buffers.bridge = tx;
        }
        if let Some(devices) = Self::checkout(playback, own, stream) {
            return Ok(devices);
        }
        let route = Arc::new(Mutex::new(Route {
            active: Some(playback.clone()),
            reusable: true,
            seen: [None; 2],
        }));
        let main = match device(own) {
            Ok(d) => d,
            Err(e) if !own.is_empty() => {
                route.lock().reusable = false;
                notice(crate::tr!(
                    "{e}, использую системное",
                    "{e}. Using the system default"
                ));
                device("")?
            }
            Err(e) => return Err(e),
        };
        let mut streams = vec![start(&route, main, false)?];
        if !stream.is_empty() && !cable {
            playback.buffers.lock().mirror = Some(VecDeque::with_capacity(MAX_LAG));
            match device(stream).and_then(|d| start(&route, d, true)) {
                Ok(s) => streams.push(s),
                Err(e) => {
                    route.lock().reusable = false;
                    playback.buffers.lock().mirror = None;
                    if playback.buffers.lock().stream_required {
                        bail!(StreamUnavailable(crate::tr!(
                            "Нет звука на стрим: {e}",
                            "No stream audio: {e}"
                        )));
                    }
                    notice(crate::tr!(
                        "Нет звука на стрим: {e}",
                        "No stream audio: {e}"
                    ));
                }
            }
        }
        Ok(Arc::new(Self {
            own: own.into(),
            stream: stream.into(),
            route,
            _streams: streams,
        }))
    }

    pub(super) fn release(self: Arc<Self>, playback: &Playback) {
        // Detach under the same short lock that covers a render. No CPAL
        // stream is opened, stopped, or dropped under this lock.
        self.route.lock().active = None;
        if let Some(idle) = &playback.idle
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            *idle.lock() = Arc::downgrade(&self);
            // A timer holds the hardware, never the engine. A later checkout
            // owns another strong reference, so old timers cannot close it.
            let expires = time::Instant::now() + IDLE;
            runtime.spawn(async move {
                time::sleep_until(expires).await;
                // Closing a driver may wait for its callback thread.
                tokio::task::spawn_blocking(move || drop(self));
            });
        }
    }
}

fn start(route: &Arc<Mutex<Route>>, device: Device, mirror: bool) -> Result<Stream> {
    // WASAPI в общем режиме сам пересчитывает частоту под устройство.
    let config = StreamConfig {
        channels: 2,
        sample_rate: RATE as u32,
        buffer_size: cpal::BufferSize::Default,
    };
    let output = route.clone();
    let errors = route.clone();
    let stream = device.build_output_stream(
        config,
        move |out: &mut [i16], info| output.lock().render(out, mirror, info.timestamp()),
        move |e| errors.lock().error(mirror, e),
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Playback, Output, Arc<Mutex<Route>>) {
        let p = Playback::new().successor();
        p.volume(1., 1.);
        p.require_stream();
        p.buffers.lock().mirror = Some(VecDeque::new());
        let route = Arc::new(Mutex::new(Route {
            active: Some(p.clone()),
            reusable: true,
            seen: [Some(Instant::now()); 2],
        }));
        let devices = Devices {
            own: "main".into(),
            stream: "side".into(),
            route: route.clone(),
            _streams: Vec::new(),
        };
        let out = Output {
            playback: p.clone(),
            devices: Some(Arc::new(devices)),
            notice: Box::new(|e| panic!("{e}")),
        };
        (p, out, route)
    }

    fn render(route: &Mutex<Route>, mirror: bool) -> [i16; 2] {
        let mut block = [123; 2];
        route.lock().render(
            &mut block,
            mirror,
            OutputStreamTimestamp {
                callback: StreamInstant::ZERO,
                playback: StreamInstant::from_millis(100),
            },
        );
        block
    }

    #[tokio::test]
    async fn handoff_waits_for_the_last_mirrored_frame_and_isolates_sessions() {
        let (p, mut out, route) = pair();
        out.write(&[100, 0, 100, 0]).await.unwrap();
        assert_eq!(render(&route, false), [100; 2]);
        {
            let mut end = std::pin::pin!(out.finish());
            assert!(futures_util::poll!(&mut end).is_pending());
            assert_eq!(render(&route, true), [100; 2]);
            assert!(matches!(
                futures_util::poll!(&mut end),
                std::task::Poll::Ready(Ok(()))
            ));
        }
        drop(out);
        assert_eq!(render(&route, false), [0; 2]);
        assert_eq!(render(&route, true), [0; 2]);
        let next = p.successor();
        next.volume(0.5, 0.25);
        next.require_stream();
        let mut out = Output::open(next.clone(), "main", "side", |e| panic!("{e}")).unwrap();
        assert!(Arc::ptr_eq(&out.devices.as_ref().unwrap().route, &route));
        assert_eq!(next.played(), 0.);
        assert_eq!(next.heard(), 0.);
        out.write(&[120, 0, 120, 0, 200, 0, 200, 0]).await.unwrap();
        assert_eq!(render(&route, false), [60; 2]);
        assert_eq!(render(&route, true), [30; 2]);
        drop(out);
        assert_eq!(render(&route, false), [0; 2]);
        assert_eq!(p.heard(), 1. / RATE as f64);
        assert_eq!(next.heard(), 1. / RATE as f64);
    }

    #[tokio::test]
    async fn changed_failed_or_stale_devices_cannot_be_reused() {
        for (own, side) in [("other", "side"), ("main", "")] {
            let (p, out, _) = pair();
            drop(out);
            assert!(Devices::checkout(&p.successor(), own, side).is_none());
        }
        for error in [ErrorKind::DeviceChanged, ErrorKind::DeviceNotAvailable] {
            let (p, out, route) = pair();
            drop(out);
            route.lock().error(true, error.into());
            assert!(Devices::checkout(&p.successor(), "main", "side").is_none());
            assert!(p.buffers.lock().warning.is_none());
        }
        let (p, out, route) = pair();
        drop(out);
        route.lock().seen[1] = Some(Instant::now() - STALE);
        assert!(Devices::checkout(&p.successor(), "main", "side").is_none());
    }

    #[tokio::test]
    #[ignore = "Checks the real three-second expiry time without an audio device."]
    async fn idle_device_lease_expires_without_another_command() {
        let (p, out, _) = pair();
        drop(out);
        let idle = p.idle.unwrap();
        assert!(idle.lock().upgrade().is_some());
        time::timeout(IDLE + Duration::from_secs(2), async {
            while idle.lock().upgrade().is_some() {
                time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
    }
}
