//! The surface drawn over the water lies where the water does.

use flow_water::{run::Run, scenes::Scene, skin::Skin, space::Split, Params};
use voxel_bodies_fixture::{CellBox, Grid};

/// A basin with a wall one voxel thick across it, water of two heights on
/// either side.
fn basin() -> Scene {
    let mut grid = Grid::filled([32, 16, 16], 1);
    grid.fill(CellBox::new([1, 1, 1], [31, 15, 15]), 0);
    grid.fill(CellBox::new([12, 1, 1], [13, 15, 15]), 1);
    Scene {
        name: "basin",
        grid,
        water: vec![
            CellBox::new([1, 1, 1], [12, 9, 15]),
            CellBox::new([13, 1, 1], [31, 4, 15]),
        ],
        acts: vec![],
        rooms: vec![],
        seconds: 0.0,
    }
}

#[test]
fn a_surface_lies_at_its_waters_level_and_stops_at_a_wall() {
    let run = Run::new(&basin(), Split::Rooms, Params::default());
    let mut skin = Skin::new(&run.grid);
    let mesh = skin.of_run(&run, 14);
    assert!(mesh.surface > 0);
    assert_eq!(mesh.surface, mesh.indices.len(), "still water has no sides");
    let (mut low, mut high) = (0, 0);
    for point in mesh.positions.as_chunks::<3>().0 {
        // The wall is from 1.5 to 1.625 m.
        let level = if point[0] < 1.56 { 9.0 } else { 4.0 } * 0.125;
        assert!((point[1] - level).abs() < 0.01, "{point:?}");
        if point[0] < 1.56 {
            high += 1;
        } else {
            low += 1;
        }
    }
    assert!(low > 0 && high > 0);
    let held = run.water.volume();
    assert!((skin.volume() - held).abs() < 1.0e-3 * held);
}
