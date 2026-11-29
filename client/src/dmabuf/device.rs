use std::fs::File;

pub fn native() -> Result<File, String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() { return wayland::device(); }
    use x11rb::{connection::Connection, protocol::dri3::ConnectionExt};
    let (connection, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let reply = connection.dri3_open(connection.setup().roots[screen].root, 0).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    Ok(reply.device_fd.into())
}

mod wayland {
    use super::*;
    use wayland_client::{Connection, Dispatch, QueueHandle, delegate_noop, protocol::wl_registry};
    use wayland_protocols::wp::linux_dmabuf::zv1::client::{zwp_linux_dmabuf_v1, zwp_linux_dmabuf_feedback_v1};

    #[derive(Default)]
    struct Feedback { device: Option<libc::dev_t>, done: bool }

    impl Dispatch<wl_registry::WlRegistry, ()> for Feedback {
        fn event(_: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, queue: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = event
                && interface == "zwp_linux_dmabuf_v1" && version >= 4 {
                registry.bind::<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, _, _>(name, 4, queue, ()).get_default_feedback(queue, ());
            }
        }
    }
    delegate_noop!(Feedback: ignore zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1);
    impl Dispatch<zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, ()> for Feedback {
        fn event(state: &mut Self, _: &zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, event: zwp_linux_dmabuf_feedback_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            match event {
                zwp_linux_dmabuf_feedback_v1::Event::MainDevice { device } => state.device = device.try_into().ok().map(libc::dev_t::from_ne_bytes),
                zwp_linux_dmabuf_feedback_v1::Event::Done => state.done = true,
                _ => {}
            }
        }
    }
    pub fn device() -> Result<File, String> {
        let connection = Connection::connect_to_env().map_err(|e| e.to_string())?;
        let mut queue = connection.new_event_queue();
        connection.display().get_registry(&queue.handle(), ());
        let mut state = Feedback::default();
        for _ in 0..3 {
            queue.roundtrip(&mut state).map_err(|e| e.to_string())?;
            if state.done { break; }
        }
        let device = state.device.ok_or("the compositor didn't advertise a DMA-BUF device")?;
        let path = format!("/sys/dev/char/{}:{}/device/drm", libc::major(device), libc::minor(device));
        let render = std::fs::read_dir(path).map_err(|e| e.to_string())?.flatten()
            .find(|p| p.file_name().to_string_lossy().starts_with("renderD")).ok_or("missing compositor render node")?;
        File::options().read(true).write(true).open(std::path::Path::new("/dev/dri").join(render.file_name())).map_err(|e| e.to_string())
    }
}
