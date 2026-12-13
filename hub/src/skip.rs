use eframe::egui::{self, Event, Key};

pub fn entered(ctx: &egui::Context, keys: &mut Vec<Key>) -> bool {
    use Key::*;
    const CODE: [Key; 8] = [ArrowUp, ArrowUp, ArrowDown, ArrowDown, ArrowLeft, ArrowRight, ArrowLeft, ArrowRight];
    ctx.input(|input| {
        for event in &input.events {
            let Event::Key { key, pressed: true, repeat: false, .. } = event else { continue };
            if !CODE.contains(key) {
                keys.clear();
                continue;
            }
            keys.push(*key);
            if keys.len() > CODE.len() { keys.remove(0); }
            if keys.as_slice() == CODE { return true; }
        }
        false
    })
}

#[cfg(not(feature = "nottester"))]
pub fn play() {
    std::thread::spawn(|| {
        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let clips: [&[u8]; 6] = [
                include_bytes!("../audio/sfx_presentation_exit_sam_1.ogg"),
                include_bytes!("../audio/sfx_presentation_exit_sam_6.ogg"),
                include_bytes!("../audio/sfx_presentation_exit_sam_7.ogg"),
                include_bytes!("../audio/sfx_presentation_exit_sam_8.ogg"),
                include_bytes!("../audio/sfx_presentation_exit_sam_9.ogg"),
                include_bytes!("../audio/sfx_presentation_exit_sam_10.ogg"),
            ];
            let random = getrandom::u32().map_err(|error| std::io::Error::other(error.to_string()))?;
            let source = rodio::Decoder::new(std::io::Cursor::new(clips[random as usize % clips.len()]))?;
            let (_stream, handle) = rodio::OutputStream::try_default()?;
            let sink = rodio::Sink::try_new(&handle)?;
            sink.append(source);
            sink.sleep_until_end();
            Ok(())
        })();
        if let Err(error) = result { eprintln!("skipping playing consequence audio: {error}"); }
    });
}
