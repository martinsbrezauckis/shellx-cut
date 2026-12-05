use super::geometry_id;

#[test]
fn geometry_id_refuses_same_size_swap_mode_change_and_restart() {
    let id = geometry_id(&[1; 32], "monitor-a", [7; 32], 1920, 1080);
    assert_eq!(id, geometry_id(&[1; 32], "monitor-a", [7; 32], 1920, 1080));
    assert_ne!(id, geometry_id(&[1; 32], "monitor-b", [7; 32], 1920, 1080));
    assert_ne!(id, geometry_id(&[1; 32], "monitor-a", [8; 32], 1920, 1080));
    assert_ne!(id, geometry_id(&[2; 32], "monitor-a", [7; 32], 1920, 1080));
    assert_ne!(id, geometry_id(&[1; 32], "monitor-a", [7; 32], 1080, 1920));
}
