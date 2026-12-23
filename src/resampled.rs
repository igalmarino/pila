//! `Resampled`: a render element whose texture is drawn at another size than
//! its own is smoothed (linear filtering), so a pixel that changes in it
//! shows a little past its place too. Smithay's damage is the place alone,
//! and what's past it would stay as it was drawn before: a trace around a
//! terminal's cursor that moved, on an output of another scale than the
//! app draws at.

use smithay::{
    backend::renderer::{
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{GlesError, GlesFrame, GlesRenderer},
        utils::{CommitCounter, DamageSet, OpaqueRegions},
        PresentationMode,
    },
    utils::{user_data::UserDataMap, Buffer, Physical, Point, Rectangle, Scale, Size, Transform},
};

/// `element`, damaged as far as its smoothing reaches (`damage_since`).
pub struct Resampled<E>(pub E);

/// `element`'s damage since `commit`, grown by how far what's drawn from a
/// texture's pixel reaches past it. As it is for one drawn at its own size,
/// pixel by pixel.
pub fn damage_since(
    element: &impl Element,
    scale: Scale<f64>,
    commit: Option<CommitCounter>,
) -> DamageSet<i32, Physical> {
    let damage = element.damage_since(scale, commit);
    if damage.is_empty() {
        return damage;
    }
    let drawn = element.geometry(scale).size;
    let Some(reach) = reach(element.src(), element.transform(), drawn) else {
        return damage;
    };
    let whole = Rectangle::from_size(drawn);
    damage
        .into_iter()
        .filter_map(|rect| {
            let loc = rect.loc - Point::from((reach.w, reach.h));
            let size = rect.size + reach.upscale(2);
            Rectangle::new(loc, size).intersection(whole)
        })
        .collect()
}

/// How many physical pixels past its place a pixel of the texture shows, to
/// each side, when `src` of it is drawn `drawn` big: half a texture's pixel,
/// at least one. `None` where each pixel is drawn on one.
fn reach(
    src: Rectangle<f64, Buffer>,
    transform: Transform,
    drawn: Size<i32, Physical>,
) -> Option<Size<i32, Physical>> {
    let src_size = transform.transform_size(src.size);
    let whole = |v: f64| (v - v.round()).abs() < 1e-3;
    let same = |a: f64, b: i32| (a - f64::from(b)).abs() < 1e-3;
    if same(src_size.w, drawn.w)
        && same(src_size.h, drawn.h)
        && whole(src.loc.x)
        && whole(src.loc.y)
    {
        return None;
    }
    let side = |src: f64, drawn: i32| {
        let ratio = f64::from(drawn) / src.max(1.0);
        (ratio / 2.0).ceil().max(1.0) as i32
    };
    Some((side(src_size.w, drawn.w), side(src_size.h, drawn.h)).into())
}

impl<E: Element> Element for Resampled<E> {
    fn id(&self) -> &Id {
        self.0.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.0.current_commit()
    }

    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.0.location(scale)
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.0.src()
    }

    fn transform(&self) -> Transform {
        self.0.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.0.geometry(scale)
    }

    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        damage_since(&self.0, scale, commit)
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.0.opaque_regions(scale)
    }

    fn alpha(&self) -> f32 {
        self.0.alpha()
    }

    fn kind(&self) -> Kind {
        self.0.kind()
    }

    fn is_framebuffer_effect(&self) -> bool {
        self.0.is_framebuffer_effect()
    }

    fn presentation_mode(&self) -> PresentationMode {
        self.0.presentation_mode()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for Resampled<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), GlesError> {
        self.0.draw(frame, src, dst, damage, opaque_regions, cache)
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.0.underlying_storage(renderer)
    }

    fn capture_framebuffer(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        cache: &UserDataMap,
    ) -> Result<(), GlesError> {
        self.0.capture_framebuffer(frame, src, dst, cache)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reach_of(src: (f64, f64, f64, f64), drawn: (i32, i32)) -> Option<(i32, i32)> {
        let (x, y, w, h) = src;
        let src = Rectangle::new((x, y).into(), (w, h).into());
        reach(src, Transform::Normal, drawn.into()).map(|r| (r.w, r.h))
    }

    #[test]
    fn damage_grows_only_where_pixels_are_smoothed() {
        // Pixel by pixel: as it is.
        assert_eq!(reach_of((0.0, 0.0, 300.0, 200.0), (300, 200)), None);
        assert_eq!(reach_of((10.0, 20.0, 300.0, 200.0), (300, 200)), None);
        // Between pixels (a cropped video), or at another size.
        assert_eq!(reach_of((0.5, 0.0, 300.0, 200.0), (300, 200)), Some((1, 1)));
        assert_eq!(reach_of((0.0, 0.0, 300.0, 200.0), (450, 300)), Some((1, 1)));
        assert_eq!(reach_of((0.0, 0.0, 300.0, 200.0), (150, 100)), Some((1, 1)));
        // Half of a texture's pixel, as large as it's drawn.
        assert_eq!(reach_of((0.0, 0.0, 10.0, 10.0), (50, 80)), Some((3, 4)));
    }

    #[test]
    fn a_turned_buffer_is_compared_turned() {
        let src = Rectangle::from_size((200.0, 300.0).into());
        assert!(reach(src, Transform::_90, (300, 200).into()).is_none());
        assert!(reach(src, Transform::Normal, (300, 200).into()).is_some());
    }
}
