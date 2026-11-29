use nc_renderer::map_types::{MapType, SideKey, sort_run};

fn key(foot: [i32; 4], layer: f32, order: f64) -> SideKey {
	SideKey { foot, drawn: foot, layer, order }
}

#[test]
fn firelocks_under_a_wide_airlock() {
	let keys = [
		key([384, 256, 416, 288], 2.6, 1.0),
		key([384, 256, 448, 288], 3.1, 2.0),
		key([416, 256, 448, 288], 2.6, 3.0),
	];
	let mut run = vec![0, 1, 2];
	run.sort_by(|&a, &b| MapType::Side.first_pass(&keys[a], &keys[b]).then(keys[a].layer.total_cmp(&keys[b].layer)));
	sort_run(&mut run, &keys);
	assert_eq!(*run.last().unwrap(), 1, "{run:?}");
}
