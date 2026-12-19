use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::dpi::PhysicalPosition;
use crate::error::EventLoopError;
use crate::event::{self, ElementState, Ime, MouseButton, StartCause};
use crate::event_loop::{self, ControlFlow, DeviceEvents};
use crate::window::{
    CustomCursor as RootCustomCursor, CustomCursorSource, Theme, WindowId as RootWindowId,
};

use super::window::OrbisWindowState;
use super::{
    DeviceId, MonitorHandle, PlatformSpecificEventLoopAttributes, WindowId, ORBIS_HEIGHT,
    ORBIS_WIDTH,
};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct RawOrbisPadState {
    buttons: u32,
    lx: u8,
    ly: u8,
    rx: u8,
    ry: u8,
    l2: u8,
    r2: u8,
    touch_points: u8,
    touch_x: u16,
    touch_y: u16,
    connected: u8,
}

const ORBIS_PAD_BUTTON_TOUCH_PAD: u32 = 0x0010_0000;

unsafe extern "C" {
    fn horizon_ps4_early_init(out_user_id: *mut i32) -> i32;
    fn horizon_ps4_pad_open(user_id: i32) -> i32;
    fn horizon_ps4_pad_read(handle: i32, out: *mut RawOrbisPadState) -> i32;
    fn horizon_ps4_ime_poll(out_utf8: *mut core::ffi::c_char, max_bytes: usize) -> i32;
}

pub struct EventLoop<T> {
    windows: Vec<Arc<OrbisWindowState>>,
    window_target: event_loop::ActiveEventLoop,
    user_events_sender: mpsc::Sender<T>,
    user_events_receiver: mpsc::Receiver<T>,
    pad_handle: i32,
}

impl<T: 'static> EventLoop<T> {
    pub(crate) fn new(_: &PlatformSpecificEventLoopAttributes) -> Result<Self, EventLoopError> {
        let mut user_id = 1i32;
        let pad_handle = unsafe {
            horizon_ps4_early_init(&mut user_id);
            horizon_ps4_pad_open(user_id)
        };
        let (user_events_sender, user_events_receiver) = mpsc::channel();
        let active = ActiveEventLoop {
            control_flow: Cell::new(ControlFlow::Poll),
            exit: Cell::new(false),
            next_id: AtomicU64::new(1),
            creates: Mutex::new(VecDeque::new()),
            redraws: Arc::new(Mutex::new(VecDeque::new())),
            destroys: Arc::new(Mutex::new(VecDeque::new())),
        };
        Ok(Self {
            windows: Vec::new(),
            window_target: event_loop::ActiveEventLoop {
                p: active,
                _marker: core::marker::PhantomData,
            },
            user_events_sender,
            user_events_receiver,
            pad_handle,
        })
    }

    pub fn run<F>(mut self, mut event_handler: F) -> Result<(), EventLoopError>
    where
        F: FnMut(event::Event<T>, &event_loop::ActiveEventLoop),
    {
        let mut start_cause = StartCause::Init;
        let mut last_touch_pos: Option<(f64, f64)> = None;
        let mut last_touch_click = false;

        loop {
            event_handler(event::Event::NewEvents(start_cause), &self.window_target);

            if start_cause == StartCause::Init {
                event_handler(event::Event::Resumed, &self.window_target);
            }

            while let Some(win) = self.window_target.p.creates.lock().unwrap().pop_front() {
                let wid = win.id;
                self.windows.push(win);
                event_handler(
                    event::Event::WindowEvent {
                        window_id: RootWindowId(wid),
                        event: event::WindowEvent::Resized(
                            (ORBIS_WIDTH, ORBIS_HEIGHT).into(),
                        ),
                    },
                    &self.window_target,
                );
                event_handler(
                    event::Event::WindowEvent {
                        window_id: RootWindowId(wid),
                        event: event::WindowEvent::Focused(true),
                    },
                    &self.window_target,
                );
            }

            while let Some(destroy_id) = self.window_target.p.destroys.lock().unwrap().pop_front() {
                event_handler(
                    event::Event::WindowEvent {
                        window_id: RootWindowId(destroy_id),
                        event: event::WindowEvent::Destroyed,
                    },
                    &self.window_target,
                );
                self.windows.retain(|w| w.id != destroy_id);
            }

            // Poll DualShock 4 touchpad -> pointer cursor & click, plus PS4 SceImeDialog text commit
            if let Some(primary) = self.windows.first() {
                let wid = RootWindowId(primary.id);
                if self.pad_handle >= 0 {
                    let mut raw = RawOrbisPadState::default();
                    if unsafe { horizon_ps4_pad_read(self.pad_handle, &mut raw) } == 0
                        && raw.connected != 0
                    {
                        if raw.touch_points > 0 {
                            // DS4 touchpad resolution is 1920x942 -> scale Y to 1080
                            let x = (raw.touch_x as f64).clamp(0.0, ORBIS_WIDTH as f64);
                            let y = ((raw.touch_y as f64) * (ORBIS_HEIGHT as f64 / 942.0))
                                .clamp(0.0, ORBIS_HEIGHT as f64);
                            if last_touch_pos != Some((x, y)) {
                                last_touch_pos = Some((x, y));
                                event_handler(
                                    event::Event::WindowEvent {
                                        window_id: wid,
                                        event: event::WindowEvent::CursorMoved {
                                            device_id: event::DeviceId(DeviceId),
                                            position: PhysicalPosition::new(x, y),
                                        },
                                    },
                                    &self.window_target,
                                );
                            }
                        }
                        let touch_click = (raw.buttons & ORBIS_PAD_BUTTON_TOUCH_PAD) != 0;
                        if touch_click != last_touch_click {
                            last_touch_click = touch_click;
                            event_handler(
                                event::Event::WindowEvent {
                                    window_id: wid,
                                    event: event::WindowEvent::MouseInput {
                                        device_id: event::DeviceId(DeviceId),
                                        state: if touch_click {
                                            ElementState::Pressed
                                        } else {
                                            ElementState::Released
                                        },
                                        button: MouseButton::Left,
                                    },
                                },
                                &self.window_target,
                            );
                        }
                    }
                }

                // Poll active PS4 SceImeDialog result if open
                let mut ime_buf = [0u8; 512];
                let ime_rc = unsafe {
                    horizon_ps4_ime_poll(
                        ime_buf.as_mut_ptr().cast::<core::ffi::c_char>(),
                        ime_buf.len(),
                    )
                };
                if ime_rc == 1 {
                    let len = ime_buf.iter().position(|&b| b == 0).unwrap_or(ime_buf.len());
                    if let Ok(committed) = std::str::from_utf8(&ime_buf[..len]) {
                        if !committed.is_empty() {
                            event_handler(
                                event::Event::WindowEvent {
                                    window_id: wid,
                                    event: event::WindowEvent::Ime(Ime::Commit(
                                        committed.to_owned(),
                                    )),
                                },
                                &self.window_target,
                            );
                        }
                    }
                }
            }

            while let Ok(user_ev) = self.user_events_receiver.try_recv() {
                event_handler(event::Event::UserEvent(user_ev), &self.window_target);
            }

            // Always drive continuous 60 Hz console redraws on the active window
            let redraw_ids: Vec<WindowId> = {
                let mut redraws = self.window_target.p.redraws.lock().unwrap();
                if redraws.is_empty() {
                    self.windows.iter().map(|w| w.id).collect()
                } else {
                    redraws.drain(..).collect()
                }
            };
            for wid in redraw_ids {
                event_handler(
                    event::Event::WindowEvent {
                        window_id: RootWindowId(wid),
                        event: event::WindowEvent::RedrawRequested,
                    },
                    &self.window_target,
                );
            }

            event_handler(event::Event::AboutToWait, &self.window_target);

            if self.window_target.p.exiting() {
                break;
            }

            match self.window_target.p.control_flow() {
                ControlFlow::Poll => {
                    start_cause = StartCause::Poll;
                }
                ControlFlow::Wait => {
                    std::thread::sleep(Duration::from_millis(4));
                    start_cause = StartCause::Poll;
                }
                ControlFlow::WaitUntil(instant) => {
                    let start = Instant::now();
                    if let Some(rem) = instant.checked_duration_since(start) {
                        std::thread::sleep(rem.min(Duration::from_millis(16)));
                    }
                    start_cause = StartCause::ResumeTimeReached {
                        start,
                        requested_resume: instant,
                    };
                }
            }
        }

        event_handler(event::Event::LoopExiting, &self.window_target);
        // Back to the caller, which still has to save and to report the error that ended the loop.
        Ok(())
    }

    pub fn window_target(&self) -> &event_loop::ActiveEventLoop {
        &self.window_target
    }

    pub fn create_proxy(&self) -> EventLoopProxy<T> {
        EventLoopProxy {
            user_events_sender: self.user_events_sender.clone(),
        }
    }
}

pub struct EventLoopProxy<T: 'static> {
    user_events_sender: mpsc::Sender<T>,
}

impl<T> EventLoopProxy<T> {
    pub fn send_event(&self, event: T) -> Result<(), event_loop::EventLoopClosed<T>> {
        self.user_events_sender
            .send(event)
            .map_err(|mpsc::SendError(x)| event_loop::EventLoopClosed(x))
    }
}

impl<T> Clone for EventLoopProxy<T> {
    fn clone(&self) -> Self {
        Self {
            user_events_sender: self.user_events_sender.clone(),
        }
    }
}

impl<T> Unpin for EventLoopProxy<T> {}

pub struct ActiveEventLoop {
    control_flow: Cell<ControlFlow>,
    exit: Cell<bool>,
    next_id: AtomicU64,
    pub(super) creates: Mutex<VecDeque<Arc<OrbisWindowState>>>,
    pub(super) redraws: Arc<Mutex<VecDeque<WindowId>>>,
    pub(super) destroys: Arc<Mutex<VecDeque<WindowId>>>,
}

impl ActiveEventLoop {
    pub(super) fn allocate_window_id(&self) -> WindowId {
        WindowId {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub fn create_custom_cursor(&self, source: CustomCursorSource) -> RootCustomCursor {
        let _ = source.inner;
        RootCustomCursor {
            inner: super::PlatformCustomCursor,
        }
    }

    pub fn primary_monitor(&self) -> Option<MonitorHandle> {
        Some(MonitorHandle)
    }

    pub fn available_monitors(&self) -> VecDeque<MonitorHandle> {
        let mut v = VecDeque::with_capacity(1);
        v.push_back(MonitorHandle);
        v
    }

    #[inline]
    pub fn listen_device_events(&self, _allowed: DeviceEvents) {}

    #[inline]
    pub fn system_theme(&self) -> Option<Theme> {
        Some(Theme::Dark)
    }

    #[cfg(feature = "rwh_06")]
    #[inline]
    pub fn raw_display_handle_rwh_06(
        &self,
    ) -> Result<rwh_06::RawDisplayHandle, rwh_06::HandleError> {
        Ok(rwh_06::RawDisplayHandle::Orbital(
            rwh_06::OrbitalDisplayHandle::new(),
        ))
    }

    pub fn set_control_flow(&self, control_flow: ControlFlow) {
        self.control_flow.set(control_flow)
    }

    pub fn control_flow(&self) -> ControlFlow {
        self.control_flow.get()
    }

    pub(crate) fn exit(&self) {
        self.exit.set(true);
    }

    pub(crate) fn exiting(&self) -> bool {
        self.exit.get()
    }

    pub(crate) fn owned_display_handle(&self) -> OwnedDisplayHandle {
        OwnedDisplayHandle
    }
}

#[derive(Clone)]
pub(crate) struct OwnedDisplayHandle;

impl OwnedDisplayHandle {
    #[cfg(feature = "rwh_06")]
    #[inline]
    pub fn raw_display_handle_rwh_06(
        &self,
    ) -> Result<rwh_06::RawDisplayHandle, rwh_06::HandleError> {
        Ok(rwh_06::OrbitalDisplayHandle::new().into())
    }
}
