use glyphon::{ContentType, RasterizeCustomGlyphRequest, RasterizedCustomGlyph};

const MASK_SIDE: usize = 48;
const MARK_SIDE: usize = 64;
const MARK: &[u8; MARK_SIDE * MARK_SIDE * 4] =
    include_bytes!("../../../../packaging/window-icon.rgba");

macro_rules! mask {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../../assets/workbench-icons/masks/",
            $name,
            ".alpha"
        ))
    };
}

#[derive(Debug, Clone, Copy)]
#[repr(u16)]
pub(super) enum WorkbenchIcon {
    CommandSearch,
    Split,
    Focus,
    Board,
    Sun,
    Moon,
    Settings,
    Mark,
    Folder,
    Branch,
    Add,
    Launch,
    Close,
    Search,
    ChevronUp,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Warning,
    Output,
    Forward,
    Activity,
    History,
    LiveOutput,
    TerminalActions,
    TakeSize,
    Sharing,
    Interrupt,
    Copy,
    Clipboard,
    Image,
    Check,
    Save,
    Refresh,
    Edit,
    Pin,
}

pub(super) fn rasterize(request: RasterizeCustomGlyphRequest) -> Option<RasterizedCustomGlyph> {
    if request.width == 0 || request.height == 0 {
        return None;
    }
    if request.id == WorkbenchIcon::Mark as u16 {
        return Some(RasterizedCustomGlyph {
            data: resize::<4>(MARK, MARK_SIDE, request),
            content_type: ContentType::Color,
        });
    }
    let mask: &[u8; MASK_SIDE * MASK_SIDE] = match request.id {
        id if id == WorkbenchIcon::CommandSearch as u16 => mask!("command-search"),
        id if id == WorkbenchIcon::Split as u16 => mask!("split"),
        id if id == WorkbenchIcon::Focus as u16 => mask!("focus"),
        id if id == WorkbenchIcon::Board as u16 => mask!("board"),
        id if id == WorkbenchIcon::Sun as u16 => mask!("sun"),
        id if id == WorkbenchIcon::Moon as u16 => mask!("moon"),
        id if id == WorkbenchIcon::Settings as u16 => mask!("settings"),
        id if id == WorkbenchIcon::Folder as u16 => mask!("folder"),
        id if id == WorkbenchIcon::Branch as u16 => mask!("branch"),
        id if id == WorkbenchIcon::Add as u16 => mask!("add"),
        id if id == WorkbenchIcon::Launch as u16 => mask!("launch"),
        id if id == WorkbenchIcon::Close as u16 => mask!("close"),
        id if id == WorkbenchIcon::Search as u16 => mask!("search"),
        id if id == WorkbenchIcon::ChevronUp as u16 => mask!("chevron-up"),
        id if id == WorkbenchIcon::ChevronDown as u16 => mask!("chevron-down"),
        id if id == WorkbenchIcon::ChevronLeft as u16 => mask!("chevron-left"),
        id if id == WorkbenchIcon::ChevronRight as u16 => mask!("chevron-right"),
        id if id == WorkbenchIcon::Warning as u16 => mask!("warning"),
        id if id == WorkbenchIcon::Output as u16 => mask!("output"),
        id if id == WorkbenchIcon::Forward as u16 => mask!("forward"),
        id if id == WorkbenchIcon::Activity as u16 => mask!("activity"),
        id if id == WorkbenchIcon::History as u16 => mask!("history"),
        id if id == WorkbenchIcon::LiveOutput as u16 => mask!("live-output"),
        id if id == WorkbenchIcon::TerminalActions as u16 => mask!("terminal-actions"),
        id if id == WorkbenchIcon::TakeSize as u16 => mask!("take-size"),
        id if id == WorkbenchIcon::Sharing as u16 => mask!("sharing"),
        id if id == WorkbenchIcon::Interrupt as u16 => mask!("interrupt"),
        id if id == WorkbenchIcon::Copy as u16 => mask!("copy"),
        id if id == WorkbenchIcon::Clipboard as u16 => mask!("clipboard"),
        id if id == WorkbenchIcon::Image as u16 => mask!("image"),
        id if id == WorkbenchIcon::Check as u16 => mask!("check"),
        id if id == WorkbenchIcon::Save as u16 => mask!("save"),
        id if id == WorkbenchIcon::Refresh as u16 => mask!("refresh"),
        id if id == WorkbenchIcon::Edit as u16 => mask!("edit"),
        id if id == WorkbenchIcon::Pin as u16 => mask!("pin"),
        _ => return None,
    };
    Some(RasterizedCustomGlyph {
        data: resize::<1>(mask, MASK_SIDE, request),
        content_type: ContentType::Mask,
    })
}

fn resize<const CHANNELS: usize>(
    source: &[u8],
    side: usize,
    request: RasterizeCustomGlyphRequest,
) -> Vec<u8> {
    let width = usize::from(request.width);
    let height = usize::from(request.height);
    let x_scale = side as f32 / width as f32;
    let y_scale = side as f32 / height as f32;
    let alpha_channel = CHANNELS - 1;
    let mut output = Vec::with_capacity(width * height * CHANNELS);

    for y in 0..height {
        for x in 0..width {
            let mut weight_sum = 0.0;
            let mut channels = [0.0; CHANNELS];
            for (source_y, y_weight) in sample_weights(y, y_scale, request.y_bin.as_float()) {
                for (source_x, x_weight) in sample_weights(x, x_scale, request.x_bin.as_float()) {
                    let weight = x_weight * y_weight;
                    weight_sum += weight;
                    if source_x < 0
                        || source_y < 0
                        || source_x as usize >= side
                        || source_y as usize >= side
                    {
                        continue;
                    }
                    let offset = (source_y as usize * side + source_x as usize) * CHANNELS;
                    let alpha = weight * f32::from(source[offset + alpha_channel]);
                    // Filter color weighted by opacity so transparent edges stay clean.
                    for channel in 0..alpha_channel {
                        channels[channel] += alpha * f32::from(source[offset + channel]);
                    }
                    channels[alpha_channel] += alpha;
                }
            }
            let alpha = channels[alpha_channel];
            for &channel in &channels[..alpha_channel] {
                output.push((channel / alpha.max(f32::MIN_POSITIVE)).round() as u8);
            }
            output.push((alpha / weight_sum).round() as u8);
        }
    }
    output
}

// Average the source area when shrinking and interpolate between pixels when enlarging.
fn sample_weights(index: usize, scale: f32, shift: f32) -> impl Iterator<Item = (isize, f32)> {
    let center = (index as f32 + 0.5 - shift) * scale;
    let radius = scale.max(1.0) * 0.5;
    let start = center - radius;
    let end = center + radius;
    (start.floor() as isize..end.ceil() as isize).map(move |sample| {
        let left = start.max(sample as f32);
        let right = end.min(sample as f32 + 1.0);
        (sample, (right - left).max(0.0))
    })
}

#[cfg(test)]
mod tests {
    use glyphon::{ContentType, cosmic_text::SubpixelBin};

    use super::{WorkbenchIcon, rasterize};

    fn request(
        icon: WorkbenchIcon,
        width: u16,
        height: u16,
        scale: f32,
    ) -> glyphon::RasterizeCustomGlyphRequest {
        glyphon::RasterizeCustomGlyphRequest {
            id: icon as u16,
            width,
            height,
            x_bin: SubpixelBin::Zero,
            y_bin: SubpixelBin::Zero,
            scale,
        }
    }

    #[test]
    fn outline_masks_stay_visible_at_fractional_and_high_dpi_scales() {
        let icons = [
            WorkbenchIcon::CommandSearch,
            WorkbenchIcon::Split,
            WorkbenchIcon::Focus,
            WorkbenchIcon::Board,
            WorkbenchIcon::Sun,
            WorkbenchIcon::Moon,
            WorkbenchIcon::Settings,
            WorkbenchIcon::Folder,
            WorkbenchIcon::Branch,
            WorkbenchIcon::Add,
            WorkbenchIcon::Launch,
            WorkbenchIcon::Close,
            WorkbenchIcon::Search,
            WorkbenchIcon::ChevronUp,
            WorkbenchIcon::ChevronDown,
            WorkbenchIcon::ChevronLeft,
            WorkbenchIcon::ChevronRight,
            WorkbenchIcon::Warning,
            WorkbenchIcon::Output,
            WorkbenchIcon::Forward,
            WorkbenchIcon::Activity,
        ];
        for (size, scale) in [(17, 1.0), (21, 1.25), (26, 1.5), (34, 2.0), (51, 3.0)] {
            let masks: Vec<_> = icons
                .iter()
                .map(|&icon| rasterize(request(icon, size, size, scale)).unwrap())
                .collect();
            for (index, mask) in masks.iter().enumerate() {
                assert_eq!(mask.content_type, ContentType::Mask);
                assert_eq!(mask.data.len(), usize::from(size).pow(2));
                assert_eq!(mask.data[0], 0);
                assert!(mask.data.iter().any(|&alpha| alpha > 127));
                assert!(masks[..index].iter().all(|other| other.data != mask.data));
            }
        }
    }

    #[test]
    fn native_mark_keeps_mint_color_and_transparent_corners() {
        let mark = rasterize(request(WorkbenchIcon::Mark, 33, 33, 1.25)).unwrap();
        assert_eq!(mark.content_type, ContentType::Color);
        assert_eq!(mark.data.len(), 33 * 33 * 4);
        assert_eq!(&mark.data[..4], &[0, 0, 0, 0]);
        assert!(mark.data.as_chunks::<4>().0.contains(&[59, 255, 158, 255]));
    }

    #[test]
    fn subpixel_offsets_move_the_mask_without_changing_bitmap_size() {
        let mut input = request(WorkbenchIcon::CommandSearch, 21, 21, 1.25);
        let aligned = rasterize(input).unwrap();
        input.x_bin = SubpixelBin::Two;
        input.y_bin = SubpixelBin::One;
        let shifted = rasterize(input).unwrap();
        assert_ne!(shifted.data, aligned.data);
        assert_eq!(shifted.data.len(), aligned.data.len());
    }

    #[test]
    fn rasterizer_rejects_empty_requests_and_unknown_icons() {
        assert!(rasterize(request(WorkbenchIcon::Board, 0, 10, 1.0)).is_none());
        let mut input = request(WorkbenchIcon::Board, 10, 10, 1.0);
        input.id = u16::MAX;
        assert!(rasterize(input).is_none());
    }
}
