//! Native ARGB painting, independent of WebKit and of the binary input mask.
use gtk::{
    cairo::{Antialias, Context, Error, Operator},
    gdk::prelude::GdkContextExt,
    gdk_pixbuf::Pixbuf,
};
use std::f64::consts::TAU;

pub(super) fn paint(
    cr: &Context,
    icon: Option<&Pixbuf>,
    running: bool,
    hovered: bool,
) -> Result<(), Error> {
    cr.set_operator(Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    cr.paint()?;
    cr.set_operator(Operator::Over);
    cr.set_antialias(Antialias::Best);
    cr.arc(36.0, 36.0, 33.5, 0.0, TAU);
    if hovered {
        cr.set_source_rgb(0.09, 0.09, 0.11);
    } else {
        cr.set_source_rgb(0.035, 0.035, 0.043);
    }
    cr.fill_preserve()?;
    if hovered {
        cr.set_source_rgba(0.22, 0.74, 0.97, 0.6);
    } else {
        cr.set_source_rgb(0.247, 0.247, 0.275);
    }
    cr.set_line_width(1.0);
    cr.stroke()?;
    if let Some(icon) = icon {
        cr.save()?;
        cr.translate(20.0, 20.0);
        cr.scale(32.0 / icon.width() as f64, 32.0 / icon.height() as f64);
        cr.set_source_pixbuf(icon, 0.0, 0.0);
        cr.paint()?;
        cr.restore()?;
    }
    cr.arc(56.0, 56.0, 5.5, 0.0, TAU);
    if running {
        cr.set_source_rgb(0.204, 0.827, 0.6);
    } else {
        cr.set_source_rgb(0.443, 0.443, 0.478);
    }
    cr.fill_preserve()?;
    cr.set_source_rgb(0.035, 0.035, 0.043);
    cr.set_line_width(1.0);
    cr.stroke()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::cairo::{Format, ImageSurface};

    #[test]
    fn native_circle_has_antialiased_alpha_at_normal_and_hidpi_scales() {
        for scale in [1, 2] {
            for hovered in [false, true] {
                let mut surface =
                    ImageSurface::create(Format::ARgb32, 72 * scale, 72 * scale).unwrap();
                let cr = Context::new(&surface).unwrap();
                cr.scale(scale as f64, scale as f64);
                paint(&cr, None, false, hovered).unwrap();
                drop(cr);
                surface.flush();
                let stride = surface.stride() as usize;
                let data = surface.data().unwrap();
                let pixel = |x: usize, y: usize| {
                    u32::from_ne_bytes(
                        data[y * stride + x * 4..y * stride + x * 4 + 4]
                            .try_into()
                            .unwrap(),
                    )
                };
                assert_eq!(pixel(0, 0) >> 24, 0);
                assert_eq!(pixel(36 * scale as usize, 36 * scale as usize) >> 24, 255);
                assert!(
                    data.chunks_exact(4).any(|bytes| {
                        let alpha = u32::from_ne_bytes(bytes.try_into().unwrap()) >> 24;
                        alpha > 0 && alpha < 255
                    }),
                    "circle edge must contain partial alpha, not a binary cutoff"
                );
            }
        }
    }

    #[test]
    fn running_state_changes_status_dot_color() {
        let mut colors = Vec::new();
        for running in [false, true] {
            let mut surface = ImageSurface::create(Format::ARgb32, 72, 72).unwrap();
            let cr = Context::new(&surface).unwrap();
            paint(&cr, None, running, false).unwrap();
            drop(cr);
            surface.flush();
            let offset = 56 * surface.stride() as usize + 56 * 4;
            let data = surface.data().unwrap();
            colors.push(u32::from_ne_bytes(
                data[offset..offset + 4].try_into().unwrap(),
            ));
        }
        assert_ne!(colors[0], colors[1]);
        assert!(((colors[1] >> 8) & 255) > ((colors[1] >> 16) & 255));
    }
}
