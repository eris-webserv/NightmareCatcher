use super::{Applied, Aux, Ctx, Found, Walk, js_round, params};
use crate::{filterargs::Alpha, gpu::passes::Shader};

const MASK_INVERSE: u16 = 1;
pub(super) const MASK_SWAP: u16 = 2;

impl Walk<'_, '_> {
	pub(super) fn alpha(&mut self, s: usize, p: &Alpha, ctx: &mut Ctx) -> Option<Applied> {
		let mask = match self.image_of(&p.mask, "alpha").filter(|m| m.rect[2] > 0.0 && m.rect[3] > 0.0) {
			Some(mask) => mask,
			None if p.flags & MASK_SWAP != 0 => {
				let t = self.surface([0.0; 4]);
				self.surfs[t].bounds = self.surfs[s].bounds;
				self.surfs[t].whole = self.surfs[s].whole;
				return Some(Applied { s: t, bx: ctx.bx });
			}
			None if p.flags & MASK_INVERSE != 0 => return Some(Applied { s, bx: ctx.bx }),
			None => Found { aux: Aux::None, rect: [0.0; 4], premultiplied: true },
		};
		if p.flags & MASK_SWAP != 0 {
			return self.mask_swap(s, p, ctx, mask);
		}
		let Some(area) = self.surfs[s].area else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let bx = ctx.bx.unwrap_or(area);
		let anchor = ctx.anchor.unwrap_or(bx);
		let (mw, mh) = (mask.rect[2], mask.rect[3]);
		let ox = js_round((anchor[0] + anchor[2]) / 2.0 + p.x - mw / 2.0);
		let oy = js_round((anchor[1] + anchor[3]) / 2.0 + p.y - mh / 2.0);
		let down = matches!(mask.aux, Aux::Atlas(_));
		let t = self.surface([0.0; 4]);
		let mut pass = params(area);
		pass.img = mask.rect;
		pass.v[0] = [ox, oy, mw, mh];
		pass.ints[0] = i32::from(p.flags & MASK_INVERSE != 0) | if down { 2 } else { 0 };
		self.queue_pass(t, Shader::Mask, s, mask.aux, pass);
		self.surfs[t].area = Some(area);
		self.surfs[t].bounds = self.surfs[s].bounds;
		self.surfs[t].whole = self.surfs[s].whole;
		Some(Applied { s: t, bx: Some(bx) })
	}
}
