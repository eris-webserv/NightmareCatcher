use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::{Op, Source};

fn target(op: &Op) -> usize {
	match op {
		Op::Clear { target, .. } | Op::Run { target, .. } | Op::Pass { target, .. } => *target,
	}
}

fn reads(op: &Op) -> [Option<usize>; 2] {
	match op {
		Op::Run { source: Source::Surface(s), .. } => [Some(*s), None],
		Op::Pass { src, aux, .. } => [Some(*src), *aux],
		_ => [None, None],
	}
}

struct Seg {
	ops: std::ops::Range<usize>,
	version: usize,
	deps: Vec<usize>,
}

#[derive(Default)]
struct Version {
	tail: Option<usize>,
	readers: Vec<usize>,
}

// a render pass costs the same however little it draws, and pooled surfaces split their parent
// into a pass per child. every clear starts a fresh version of its surface, so the only real
// constraints are reads, and each version's work can be gathered into one pass, children first
pub fn schedule(ops: Vec<Op>, root: usize) -> (Vec<Op>, usize, usize) {
	nc_tracy::zone!("compose::schedule");
	let mut live: Vec<Option<usize>> = Vec::new();
	let mut versions: Vec<Version> = Vec::new();
	let mut read_versions: Vec<[Option<usize>; 2]> = Vec::with_capacity(ops.len());
	let mut segs: Vec<Seg> = Vec::new();
	let version_of = |p: usize, fresh: bool, live: &mut Vec<Option<usize>>, versions: &mut Vec<Version>| {
		if live.len() <= p {
			live.resize(p + 1, None);
		}
		match live[p] {
			Some(v) if !fresh => v,
			_ => {
				versions.push(Version::default());
				live[p] = Some(versions.len() - 1);
				versions.len() - 1
			}
		}
	};
	for (i, op) in ops.iter().enumerate() {
		let rv = reads(op).map(|r| r.map(|p| version_of(p, false, &mut live, &mut versions)));
		read_versions.push(rv);
		let clear = matches!(op, Op::Clear { .. });
		let v = version_of(target(op), clear, &mut live, &mut versions);
		let joins = !clear && segs.last().is_some_and(|s| s.version == v && s.ops.end == i);
		if !joins {
			let mut deps: Vec<usize> = versions[v].tail.into_iter().collect();
			deps.append(&mut versions[v].readers);
			segs.push(Seg { ops: i..i, version: v, deps });
			versions[v].tail = Some(segs.len() - 1);
		}
		let s = segs.len() - 1;
		segs[s].ops.end = i + 1;
		for r in rv.into_iter().flatten() {
			if let Some(t) = versions[r].tail {
				segs[s].deps.push(t);
			}
			versions[r].readers.push(s);
		}
	}
	let root_version = live.get(root).copied().flatten();
	let last: Vec<usize> = {
		let mut last = vec![0; versions.len()];
		for (i, s) in segs.iter().enumerate() {
			last[s.version] = i;
		}
		last
	};
	let mut waiting = vec![0usize; segs.len()];
	let mut after: Vec<Vec<usize>> = vec![Vec::new(); segs.len()];
	for (i, s) in segs.iter().enumerate() {
		for &d in &s.deps {
			if d != i {
				waiting[i] += 1;
				after[d].push(i);
			}
		}
	}
	let mut ready: BinaryHeap<Reverse<(usize, usize)>> =
		(0..segs.len()).filter(|&i| waiting[i] == 0).map(|i| Reverse((last[segs[i].version], i))).collect();
	let mut order = Vec::with_capacity(segs.len());
	while let Some(Reverse((_, i))) = ready.pop() {
		order.push(i);
		for &n in &after[i] {
			waiting[n] -= 1;
			if waiting[n] == 0 {
				ready.push(Reverse((last[segs[n].version], n)));
			}
		}
	}
	debug_assert_eq!(order.len(), segs.len(), "segment dependencies form a cycle");
	let mut end = vec![0usize; versions.len()];
	for (at, &i) in order.iter().enumerate() {
		let s = &segs[i];
		end[s.version] = at;
		for rv in &read_versions[s.ops.clone()] {
			for r in rv.iter().flatten() {
				end[*r] = end[*r].max(at);
			}
		}
	}
	if let Some(v) = root_version {
		end[v] = usize::MAX;
	}
	let mut freed: Vec<Vec<usize>> = vec![Vec::new(); order.len()];
	for (v, &e) in end.iter().enumerate() {
		if e < order.len() {
			freed[e].push(v);
		}
	}
	let mut phys: Vec<Option<usize>> = vec![None; versions.len()];
	let (mut free, mut count) = (Vec::new(), 0);
	let mut take = |free: &mut Vec<usize>| {
		free.pop().unwrap_or_else(|| {
			count += 1;
			count - 1
		})
	};
	let mut out = Vec::with_capacity(ops.len());
	for (at, &i) in order.iter().enumerate() {
		let s = &segs[i];
		for v in std::iter::once(s.version).chain(read_versions[s.ops.clone()].iter().flatten().flatten().copied()) {
			if phys[v].is_none() {
				phys[v] = Some(take(&mut free));
			}
		}
		for k in s.ops.clone() {
			let p = |v: usize| phys[v].expect("allocated above");
			let [r0, r1] = read_versions[k];
			let mut op = ops[k].clone();
			match &mut op {
				Op::Clear { target, .. } => *target = p(s.version),
				Op::Run { target, source, .. } => {
					*target = p(s.version);
					if let (Source::Surface(src), Some(r)) = (source, r0) {
						*src = p(r);
					}
				}
				Op::Pass { target, src, aux, .. } => {
					*target = p(s.version);
					*src = p(r0.expect("a pass reads its source"));
					*aux = r1.map(p);
				}
			}
			out.push(op);
		}
		for &v in &freed[at] {
			if let Some(p) = phys[v] {
				free.push(p);
			}
		}
	}
	let root = root_version.and_then(|v| phys[v]).unwrap_or(root);
	(out, root, count.max(root + 1))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::compose::Blend;

	fn clear(target: usize) -> Op {
		Op::Clear { target, rgba: [0.0; 4] }
	}

	fn draw(target: usize, source: Source, from: u32) -> Op {
		Op::Run { target, blend: Blend::Default, source, from, n: 1 }
	}

	#[test]
	fn children_go_first_and_parents_draw_in_one_pass() {
		let ops = vec![
			clear(0),
			draw(0, Source::Atlas, 0),
			clear(1),
			draw(1, Source::Atlas, 1),
			draw(0, Source::Surface(1), 2),
			clear(1),
			draw(1, Source::Atlas, 3),
			draw(0, Source::Surface(1), 4),
			draw(0, Source::Atlas, 5),
		];
		let (out, root, count) = schedule(ops, 0);
		let switches = out.windows(2).filter(|w| target(&w[0]) != target(&w[1]) || matches!(w[1], Op::Clear { .. })).count();
		assert_eq!(switches + 1, 3);
		assert_eq!(count, 3);
		let froms = |t: usize| out.iter().filter(|op| target(op) == t).filter_map(|op| match op { Op::Run { from, .. } => Some(*from), _ => None }).collect::<Vec<_>>();
		assert_eq!(froms(root), [0, 2, 4, 5]);
		let child_of = |from: u32| out.iter().find_map(|op| match op { Op::Run { from: f, source: Source::Surface(s), .. } if *f == from => Some(*s), _ => None }).unwrap();
		assert_eq!(froms(child_of(2)), [1]);
		assert_eq!(froms(child_of(4)), [3]);
	}
}
