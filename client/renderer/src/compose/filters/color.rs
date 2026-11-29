use super::{Applied, Aux, Ctx, Walk, params, whole};
use crate::{filterargs::Color, gpu::passes::Shader};

impl Walk<'_, '_> {
	pub(super) fn color(&mut self, s: usize, p: &Color, ctx: &mut Ctx) -> Option<Applied> {
		let m = p.matrix?;
		let area = if m[19] > 0.0 {
			Some(self.surfs[s].bounds.unwrap_or(whole(self.env.frame)))
		} else {
			self.surfs[s].area
		};
		let Some(area) = area else {
			return Some(Applied { s, bx: ctx.bx });
		};
		let t = self.surface([0.0; 4]);
		let mut pass = params(area);
		for (column, chunk) in m.as_chunks::<4>().0.iter().enumerate() {
			pass.v[column] = *chunk;
		}
		pass.ints[0] = i32::from(p.space & 3);
		self.queue_pass(t, Shader::Color, s, Aux::None, pass);
		self.surfs[t].area = Some(area);
		self.surfs[t].bounds = self.surfs[s].bounds;
		self.surfs[t].whole = self.surfs[s].whole;
		Some(Applied { s: t, bx: ctx.bx })
	}
}
