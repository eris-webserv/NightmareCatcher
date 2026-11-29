// from seeker-mcp's core/render/ddmi.mjs (Sophie Wallace, WTFPL)
pub const MAGIC: [u8; 4] = *b"DDMI";

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
	Icon(u32),
	Color([u8; 4]),
	Number(f32),
	Text(String),
	Copy,
	Nothing,
	Extract { dir: i8, frame: i8, moving: i8 },
	Insert {
		dir: i8,
		frame: i8,
		moving: i8,
		delay: f32,
	},
	Blend { mode: u8, x: i16, y: i16 },
	Intensity { r: f32, g: f32, b: f32 },
	Flip(i8),
	Turn(f32),
	Shift { dir: i8, offset: i16, wrap: u8 },
	SwapColor { flag: u8 },
	DrawBox { x1: i16, y1: i16, x2: i16, y2: i16 },
	MapColors(Vec<f32>),
	Scale { w: i16, h: i16 },
	Crop { x1: i16, y1: i16, x2: i16, y2: i16 },
}

pub fn is_ddmi(bytes: &[u8]) -> bool {
	bytes.len() >= 8 && bytes[..4] == MAGIC
}

pub fn refs(ops: &[Op]) -> impl Iterator<Item = u32> + '_ {
	ops.iter().filter_map(|op| match op {
		Op::Icon(id) => Some(*id),
		_ => None,
	})
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Op>, String> {
	if !is_ddmi(bytes) {
		return Err("not a DDMI".to_owned());
	}
	let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
	let code = bytes
		.get(8..8 + len)
		.ok_or_else(|| format!("DDMI short ({} of {len} bytes)", bytes.len() - 8))?;
	let mut input = Code(code);
	let mut ops = Vec::new();
	while let Some(&op) = input.0.first()
		&& op != 0
	{
		input.0 = &input.0[1..];
		let short = || format!("DDMI op {op:#04x} runs past the end");
		let mut next = || -> Option<Op> {
			Some(match op {
				0x01 => {
					let id = input.u32()?;
					input.u8()?;
					Op::Icon(id)
				}
				0x03 => Op::Color(input.array()?),
				0x04 => Op::Number(input.f32()?),
				0x05 => {
					let end = input.0.iter().position(|&b| b == 0)?;
					let text = String::from_utf8_lossy(&input.0[..end]).into_owned();
					input.0 = &input.0[end + 1..];
					Op::Text(text)
				}
				0x06 => Op::Copy,
				0x3f => Op::Nothing,
				0x40 => Op::Extract {
					dir: input.i8()?,
					frame: input.i8()?,
					moving: input.i8()?,
				},
				0x41 | 0x4e => Op::Insert {
					dir: input.i8()?,
					frame: input.i8()?,
					moving: input.i8()?,
					delay: if op == 0x41 {
						input.u32()? as i32 as f32
					} else {
						input.f32()?
					},
				},
				0x42 => Op::Blend {
					mode: input.u8()?,
					x: 1,
					y: 1,
				},
				0x4d => Op::Blend {
					mode: input.u8()?,
					x: input.i16()?,
					y: input.i16()?,
				},
				0x43 => Op::Intensity {
					r: input.f32()?,
					g: input.f32()?,
					b: input.f32()?,
				},
				0x44 => Op::Flip(input.i8()?),
				0x45 | 0x46 => Op::Turn(input.f32()?),
				0x47 => Op::Shift {
					dir: input.i8()?,
					offset: input.i16()?,
					wrap: input.u8()?,
				},
				0x48 => Op::SwapColor { flag: input.u8()? },
				0x49 => Op::DrawBox {
					x1: input.i16()?,
					y1: input.i16()?,
					x2: input.i16()?,
					y2: input.i16()?,
				},
				0x4a => {
					let count = input.u8()?.min(20);
					Op::MapColors((0..count).map(|_| input.f32()).collect::<Option<_>>()?)
				}
				0x4b => Op::Scale {
					w: input.i16()?,
					h: input.i16()?,
				},
				0x4c => Op::Crop {
					x1: input.i16()?,
					y1: input.i16()?,
					x2: input.i16()?,
					y2: input.i16()?,
				},
				_ => return None,
			})
		};
		match next() {
			Some(parsed) => ops.push(parsed),
			None if matches!(op, 0x01..=0x06 | 0x3f..=0x4e) => return Err(short()),
			None => return Err(format!("DDMI op {op:#04x} unknown")),
		}
	}
	Ok(ops)
}

struct Code<'a>(&'a [u8]);

impl Code<'_> {
	fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
		let (taken, rest) = self.0.split_first_chunk::<N>()?;
		self.0 = rest;
		Some(*taken)
	}

	fn u8(&mut self) -> Option<u8> {
		self.array::<1>().map(|[b]| b)
	}

	fn i8(&mut self) -> Option<i8> {
		self.u8().map(|b| b as i8)
	}

	fn i16(&mut self) -> Option<i16> {
		self.array().map(i16::from_le_bytes)
	}

	fn u32(&mut self) -> Option<u32> {
		self.array().map(u32::from_le_bytes)
	}

	fn f32(&mut self) -> Option<f32> {
		self.array().map(f32::from_le_bytes)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn hex(text: &str) -> Vec<u8> {
		(0..text.len())
			.step_by(2)
			.map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
			.collect()
	}

	#[test]
	fn a_recipe_from_tgstation_parses() {
		let ops = parse(&hex("44444d4911000000010f0900000805666c6f6f720040000000")).unwrap();
		assert_eq!(ops, [
			Op::Icon(2319),
			Op::Text("floor".to_owned()),
			Op::Extract {
				dir: 0,
				frame: 0,
				moving: 0
			},
		]);
	}

	#[test]
	fn every_op_seeker_recorded_parses_to_the_end() {
		for (name, recipe, len) in [
			(
				"chain",
				"44444d492a00000001000000000805616e696d0040ffffff03ff0000ff4204450000b44247000200004c000002001e002000",
				8,
			),
			(
				"blend_small",
				"44444d492100000001000000000805646972730040ffffff0101000000084b100018004d0714000c00",
				6,
			),
			(
				"insert_small",
				"44444d492a00000001000000000805646972730040ffffff0101000000084b1000180005736d616c6c0041ffff0000000000",
				7,
			),
		] {
			let ops = parse(&hex(recipe)).unwrap_or_else(|err| panic!("{name}: {err}"));
			assert_eq!(ops.len(), len, "{name}: {ops:?}");
		}
		let ops = parse(&hex(
			"44444d494d000000018d0a00000805686169725f7665727973686f72746f766572657965616c7465726e6174650040ffffff018f0a00000805686964655f61626f76655f34356465670040ffffff47000000004200",
		))
		.unwrap();
		assert_eq!(refs(&ops).collect::<Vec<_>>(), [2701, 2703]);
		assert_eq!(ops[6], Op::Shift {
			dir: 0,
			offset: 0,
			wrap: 0
		});
	}

	#[test]
	fn a_recipe_cut_short_is_refused() {
		let err = parse(&hex("44444d4903000000010000")).unwrap_err();
		assert!(err.contains("runs past the end"), "{err}");
		let err = parse(&hex("44444d4910000000010000")).unwrap_err();
		assert!(err.contains("short"), "{err}");
	}
}
