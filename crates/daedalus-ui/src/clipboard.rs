use super::DaedalusApp;

pub(super) enum TerminalClipboard {
    Text(String),
    Png(Vec<u8>),
}

fn terminal_clipboard(
    image: Result<arboard::ImageData<'_>, arboard::Error>,
    text: impl FnOnce() -> Result<String, String>,
) -> Result<TerminalClipboard, String> {
    let Ok(image) = image else {
        return text().map(TerminalClipboard::Text);
    };
    let (width, height) = (image.width, image.height);
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || width * height > 16 * 1024 * 1024
        || image.bytes.len() != width * height * 4
    {
        return Err("Invalid clipboard image or dimensions too large.".into());
    }
    // A fixed slice bounds encoded output even for incompressible screenshots.
    let mut buffer = vec![0; super::terminal_image::MAX_BYTES as usize];
    let mut output = std::io::Cursor::new(buffer.as_mut_slice());
    let mut encoder = png::Encoder::new(&mut output, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| {
            writer.write_image_data(&image.bytes)?;
            writer.finish()
        })
        .map_err(|_| "Cannot encode clipboard image as a PNG of at most 1 MiB.")?;
    let size = output.position() as usize;
    buffer.truncate(size);
    Ok(TerminalClipboard::Png(buffer))
}

impl DaedalusApp {
    pub(super) fn read_terminal_clipboard(&mut self) -> Result<TerminalClipboard, String> {
        let image = self.ensure_clipboard()?.get_image();
        terminal_clipboard(image, || self.read_clipboard_text())
    }

    fn ensure_clipboard(&mut self) -> Result<&mut arboard::Clipboard, String> {
        if self.clipboard.is_none() {
            let cb =
                arboard::Clipboard::new().map_err(|err| format!("Clipboard unavailable: {err}"))?;
            self.clipboard = Some(cb);
        }
        Ok(self.clipboard.as_mut().expect("clipboard initialized"))
    }

    pub(super) fn read_clipboard_text(&mut self) -> Result<String, String> {
        self.ensure_clipboard()?
            .get_text()
            .map_err(|error| format!("Failed to read clipboard: {error}"))
    }

    pub(super) fn write_clipboard_text(&mut self, text: String) -> Result<(), String> {
        #[cfg(test)]
        if let Some(captured) = &mut self.captured_clipboard {
            *captured = text;
            return Ok(());
        }
        self.ensure_clipboard()?
            .set_text(text)
            .map_err(|error| format!("Failed to copy to clipboard: {error}"))
    }

    pub(super) fn clipboard_text(&mut self) -> Option<String> {
        match self.read_clipboard_text() {
            Ok(text) => (!text.is_empty()).then_some(text),
            Err(err) => {
                self.show_toast(err, true);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn terminal_clipboard_keeps_windows_text_fallback_and_reports_unavailable_clipboard() {
        for error in [
            arboard::Error::ContentNotAvailable,
            arboard::Error::ConversionFailure,
        ] {
            assert!(
                matches!(terminal_clipboard(Err(error), || Ok("line\r\n".into())),
                Ok(TerminalClipboard::Text(text)) if text == "line\r\n")
            );
        }
        assert!(
            matches!(terminal_clipboard(Err(arboard::Error::ClipboardOccupied), || Err("Unavailable".into())),
            Err(error) if error.contains("Unavailable"))
        );
    }

    #[test]
    fn terminal_clipboard_converts_rgba_and_rejects_oversize_without_sending_text() {
        let read = |width, height, bytes| {
            terminal_clipboard(
                Ok(arboard::ImageData {
                    width,
                    height,
                    bytes: Cow::Owned(bytes),
                }),
                || panic!("text fallback after an image"),
            )
        };
        let Ok(TerminalClipboard::Png(png)) = read(1, 1, vec![1, 2, 3, 4]) else {
            panic!()
        };
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut pixels = [0; 4];
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels, [1, 2, 3, 4]);
        assert!(read(usize::MAX, 1, vec![]).is_err());
        assert!(read(8192, 8192, vec![]).is_err());
        assert!(read(2, 3, vec![0; 4]).is_err());
        let mut seed = 42u32;
        let noise = (0..1024 * 512 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 24) as u8
            })
            .collect();
        assert!(read(1024, 512, noise).is_err());
    }
}
