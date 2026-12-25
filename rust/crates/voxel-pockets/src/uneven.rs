/// How much stronger or weaker than others of its kind a voxel is, from -1 to
/// 1: in lumps some voxels wide, so that what breaks breaks in pieces and leaves
/// ragged holes. The same voxel always is alike.
pub fn uneven(voxel: [usize; 3]) -> f64 {
    let lump = |by: usize, seed: u64| {
        let mut hash = seed;
        for along in voxel {
            hash = (hash ^ (along / by) as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            hash ^= hash >> 29;
        }
        (hash >> 40) as f64 / (1u64 << 24) as f64
    };
    1.2 * lump(3, 1) + 0.8 * lump(1, 2) - 1.0
}
