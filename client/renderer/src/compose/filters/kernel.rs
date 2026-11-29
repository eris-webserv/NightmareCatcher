fn fr(x: f64) -> f64 {
	f64::from(x as f32)
}

pub const MAX_TAPS: usize = 128;

pub struct Paired {
	pub weight: Vec<f64>,
	pub offset: Vec<f64>,
}

pub fn paired_kernel(size: f64) -> Paired {
	let s2 = size * size;
	let k = 0.5 / s2;
	let w0 = 1.0 / (s2 * std::f64::consts::TAU).sqrt();
	let mut w = vec![w0];
	let mut sum = w0;
	let mut n = 1;
	while n < 19 {
		let v = (-f64::from(n * n) * k).exp() * w0;
		if (n & 1) == 1 && v < 0.001 {
			break;
		}
		w.push(v);
		sum += 2.0 * v;
		n += 1;
	}
	let w: Vec<f64> = w.iter().map(|v| v / sum).collect();
	let mut weight = vec![fr(w[0])];
	let mut offset = vec![0.0];
	let mut i = 1;
	while i + 1 < n as usize {
		let t = w[i] + w[i + 1];
		weight.push(fr(t));
		offset.push(fr(w[i + 1] / t + i as f64));
		i += 2;
	}
	Paired { weight, offset }
}

struct BlurPass {
	kernel: Paired,
	r: f64,
}

fn blur_passes(size: f64) -> Vec<BlurPass> {
	fn one(size: f64, nested: bool, out: &mut Vec<BlurPass>) {
		let mut sz = fr(size);
		if !nested {
			while sz > 6.0 {
				let p;
				if sz <= 8.485281374220001 {
					p = fr((fr(sz * sz) - 36.0).sqrt());
					sz = 6.0;
				} else {
					p = sz.min(100.0);
					sz = fr(p * 0.5);
				}
				one(p, true, out);
			}
		}
		let mut kernel = if sz <= 6.0 {
			paired_kernel(sz)
		} else {
			paired_kernel(6.0)
		};
		if sz > 6.0 {
			let st = fr(sz / 7.0);
			for o in &mut kernel.offset {
				*o = fr(*o * st);
			}
		}
		let r = kernel.offset[kernel.offset.len() - 1].ceil().min(100.0);
		out.push(BlurPass { kernel, r });
	}
	let mut out = Vec::new();
	if size.abs() >= 0.001 {
		one(size, false, &mut out);
	}
	out
}

fn discrete(kernel: &Paired) -> Vec<f64> {
	let r = kernel.offset[kernel.offset.len() - 1].ceil() as usize + 1;
	let mut k = vec![0.0; 2 * r + 1];
	k[r] += kernel.weight[0];
	for j in 1..kernel.weight.len() {
		let o = kernel.offset[j];
		let i = o.floor();
		let f = o - i;
		let i = i as usize;
		k[r + i] += kernel.weight[j] * (1.0 - f);
		k[r - i] += kernel.weight[j] * (1.0 - f);
		if f != 0.0 {
			k[r + i + 1] += kernel.weight[j] * f;
			k[r - i - 1] += kernel.weight[j] * f;
		}
	}
	k
}

fn convolve(a: &[f64], b: &[f64]) -> Vec<f64> {
	let mut out = vec![0.0; a.len() + b.len() - 1];
	for (i, &x) in a.iter().enumerate().filter(|&(_, &x)| x != 0.0) {
		for (j, &y) in b.iter().enumerate() {
			out[i + j] += x * y;
		}
	}
	out
}

pub struct Kernel {
	pub k: Vec<f64>,
	pub r: usize,
	pub g: f64,
	pub cut: bool,
}

impl Kernel {
	pub fn of(size: f64) -> Option<Self> {
		let passes = blur_passes(size.abs());
		if passes.is_empty() {
			return None;
		}
		let mut k: Option<Vec<f64>> = None;
		let mut g = 0.0;
		for pass in &passes {
			let d = discrete(&pass.kernel);
			k = Some(match k {
				Some(k) => convolve(&k, &d),
				None => d,
			});
			g += pass.r;
		}
		let mut k = k.expect("a blur has a pass");
		let mut r = (k.len() - 1) / 2;
		while r > 0 && k[0].abs() < 1e-7 && k[k.len() - 1].abs() < 1e-7 {
			k = k[1..k.len() - 1].to_vec();
			r -= 1;
		}
		let mut cut = false;
		if 2 * r + 1 > MAX_TAPS - 2 {
			let nr = (MAX_TAPS - 2) / 2 - 1;
			k = k[r - nr..=r + nr].to_vec();
			r = nr;
			cut = true;
			let sum: f64 = k.iter().sum();
			for v in &mut k {
				*v /= sum;
			}
		}
		Some(Self { k, r, g, cut })
	}

	pub fn one() -> Self {
		Self {
			k: vec![1.0],
			r: 0,
			g: 0.0,
			cut: false,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
	pub size: f64,
	pub sharp: bool,
	pub diag: bool,
	pub inv: bool,
	pub r: f64,
	pub spread: bool,
}

const SHARP: u32 = 1;
const SQUARE: u32 = 2;
const NESTED: u32 = 1;
const NO_GROWTH: u32 = 2;
const INVERSE: u32 = 4;

pub fn outline_passes(size: f64, flags: u32) -> Vec<Line> {
	fn rec(mut sz: f64, fl: u32, mut md: u32, out: &mut Vec<Line>) {
		if md & NESTED == 0 && sz > 1.0 {
			if fl & SQUARE == 0 {
				if fl & SHARP != 0 && sz > 1.5 {
					let f = fr(sz * 0.5).floor().max(1.0);
					rec(f, fl | SQUARE, md, out);
					md &= !INVERSE;
					sz = fr(sz - f);
				}
				let mut st = 1.0;
				if sz > 1.0 {
					loop {
						if sz <= fr(st + st) && st > 2.0 {
							st = fr(sz * 0.5);
						}
						rec(st, fl, md | NESTED, out);
						sz = fr(sz - st);
						st = fr(st * 1.75);
						md &= !INVERSE;
						if st >= sz {
							break;
						}
					}
				}
			} else {
				let mut st = 1.0;
				if sz > 1.0 {
					loop {
						rec(st, fl, md | NESTED, out);
						sz = fr(sz - st);
						st = fr(st + st);
						md &= !INVERSE;
						if st >= sz {
							break;
						}
					}
				}
			}
		}
		out.push(Line {
			size: sz,
			sharp: fl & SHARP != 0,
			diag: fl & SQUARE == 0,
			inv: md & INVERSE != 0,
			r: if md & NO_GROWTH != 0 { 0.0 } else { sz.ceil() },
			spread: false,
		});
	}
	let mut out = Vec::new();
	let mut size = fr(size);
	let mut mode = 0;
	if size < 0.0 {
		size = fr(-size);
		mode = INVERSE | NO_GROWTH;
	}
	rec(size, flags, mode, &mut out);
	out
}

pub fn spread_passes(size: f64) -> Vec<Line> {
	fn rec(sz: f64, nested: bool, out: &mut Vec<Line>) {
		let mut sz = fr(sz);
		if !nested && sz > 1.0 {
			let mut st = 1.0;
			loop {
				if sz <= fr(st + st) && st > 2.0 {
					st = fr(sz * 0.5);
				}
				rec(st, true, out);
				sz = fr(sz - st);
				st = fr(st * 1.75);
				if st >= sz {
					break;
				}
			}
		}
		out.push(Line {
			size: sz,
			sharp: false,
			diag: true,
			inv: false,
			r: sz.ceil(),
			spread: true,
		});
	}
	let mut out = Vec::new();
	rec(size, false, &mut out);
	out
}

#[cfg(test)]
mod tests {
	use super::{Kernel, outline_passes, spread_passes};

	#[test]
	fn blur_kernels_match_seeker() {
		let expected = [
			(
				0.5,
				5,
				2,
				2.0,
				false,
				0.7865707278251648,
				0.10645076930740771,
				0.0002638667800098915,
				1.0,
			),
			(
				1.0,
				9,
				4,
				4.0,
				false,
				0.3989434838294983,
				0.24197145220864513,
				0.00013383017594748026,
				1.0000000121071935,
			),
			(
				2.5,
				17,
				8,
				8.0,
				false,
				0.1596759408712387,
				0.147399465044181,
				0.0009542276807810168,
				1.0000000223517418,
			),
			(
				6.0,
				37,
				18,
				18.0,
				false,
				0.06662513315677643,
				0.0657061812873625,
				0.0007401376901379209,
				0.9999999976716936,
			),
			(
				7.0,
				61,
				30,
				30.0,
				false,
				0.05713334417128409,
				0.0565531359166766,
				3.222156980521932e-7,
				0.9999999906867743,
			),
			(
				20.0,
				125,
				62,
				89.0,
				true,
				0.020274047668878595,
				0.020256302870553976,
				0.0001069816019500636,
				1.0,
			),
			(
				150.0,
				125,
				62,
				319.0,
				true,
				0.008533773443403175,
				0.008533343794377566,
				0.007013262448133836,
				1.0,
			),
			(
				-3.0,
				21,
				10,
				10.0,
				false,
				0.13303901255130768,
				0.12584949124934752,
				0.0005143180210609444,
				1.0000000055879354,
			),
		];
		for (size, taps, r, g, cut, centre, next, last, sum) in expected {
			let k = Kernel::of(size).expect("a blur");
			assert_eq!(
				(k.k.len(), k.r, k.g, k.cut),
				(taps, r, g, cut),
				"size {size}"
			);
			let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
			assert!(close(k.k[k.r], centre), "size {size} centre");
			assert!(close(k.k[k.r + 1], next), "size {size} next");
			assert!(close(k.k[k.k.len() - 1], last), "size {size} last");
			assert!(close(k.k.iter().sum::<f64>(), sum), "size {size} sum");
		}
	}

	#[test]
	fn outline_passes_match_seeker() {
		type Expected = (f64, u32, &'static [(f64, bool, bool, bool, f64)]);
		let expected: [Expected; 14] = [
			(1.0, 0, &[(1.0, false, true, false, 1.0)]),
			(1.5, 0, &[
				(1.0, false, true, false, 1.0),
				(0.5, false, true, false, 1.0),
			]),
			(3.0, 0, &[
				(1.0, false, true, false, 1.0),
				(1.75, false, true, false, 2.0),
				(0.25, false, true, false, 1.0),
			]),
			(3.0, 1, &[
				(1.0, true, false, false, 1.0),
				(1.0, true, true, false, 1.0),
				(1.0, true, true, false, 1.0),
			]),
			(3.0, 2, &[
				(1.0, false, false, false, 1.0),
				(2.0, false, false, false, 2.0),
			]),
			(5.5, 3, &[
				(1.0, true, false, false, 1.0),
				(2.0, true, false, false, 2.0),
				(2.5, true, false, false, 3.0),
			]),
			(-3.0, 0, &[
				(1.0, false, true, true, 0.0),
				(1.75, false, true, false, 0.0),
				(0.25, false, true, false, 0.0),
			]),
			(10.0, 0, &[
				(1.0, false, true, false, 1.0),
				(1.75, false, true, false, 2.0),
				(3.0625, false, true, false, 4.0),
				(4.1875, false, true, false, 5.0),
			]),
			(10.0, 2, &[
				(1.0, false, false, false, 1.0),
				(2.0, false, false, false, 2.0),
				(4.0, false, false, false, 4.0),
				(3.0, false, false, false, 3.0),
			]),
			(-4.5, 1, &[
				(1.0, true, false, true, 0.0),
				(1.0, true, false, false, 0.0),
				(1.0, true, true, false, 0.0),
				(1.5, true, true, false, 0.0),
			]),
			(2.7, 0, &[
				(1.0, false, true, false, 1.0),
				(1.7000000476837158, false, true, false, 2.0),
			]),
			(7.3, 3, &[
				(1.0, true, false, false, 1.0),
				(2.0, true, false, false, 2.0),
				(4.0, true, false, false, 4.0),
				(0.3000001907348633, true, false, false, 1.0),
			]),
			(0.3, 0, &[(0.30000001192092896, false, true, false, 1.0)]),
			(-6.1, 0, &[
				(1.0, false, true, true, 0.0),
				(1.75, false, true, false, 0.0),
				(1.6749999523162842, false, true, false, 0.0),
				(1.6749999523162842, false, true, false, 0.0),
			]),
		];
		for (size, flags, passes) in expected {
			let got: Vec<_> = outline_passes(size, flags)
				.iter()
				.map(|p| (p.size, p.sharp, p.diag, p.inv, p.r))
				.collect();
			assert_eq!(got, passes, "size {size} flags {flags}");
		}
	}

	#[test]
	fn spread_passes_match_seeker() {
		let expected: [(f64, &[(f64, f64)]); 6] = [
			(0.5, &[(0.5, 1.0)]),
			(1.0, &[(1.0, 1.0)]),
			(3.5, &[(1.0, 1.0), (1.75, 2.0), (0.75, 1.0)]),
			(12.0, &[
				(1.0, 1.0),
				(1.75, 2.0),
				(3.0625, 4.0),
				(3.09375, 4.0),
				(3.09375, 4.0),
			]),
			(2.7, &[(1.0, 1.0), (1.7000000476837158, 2.0)]),
			(9.3, &[
				(1.0, 1.0),
				(1.75, 2.0),
				(3.0625, 4.0),
				(3.4875001907348633, 4.0),
			]),
		];
		for (size, passes) in expected {
			let got: Vec<_> = spread_passes(size).iter().map(|p| (p.size, p.r)).collect();
			assert_eq!(got, passes, "size {size}");
		}
	}
}
