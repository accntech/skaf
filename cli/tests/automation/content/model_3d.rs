use crate::support::run_with_local_home;
use serde_json::json;
use std::fs;

#[test]
fn synthetic_tetrahedron_renders_after_reopening_its_annotation() {
    use pdfcer_3d::{MeshScene, SceneMesh, SceneNode, ScenePrimitive, write_prc};
    let geometry = ScenePrimitive {
        positions: vec![[0., 0., 0.], [2., 0., 0.], [0., 2., 0.], [0., 0., 2.]],
        triangles: vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]],
        ..Default::default()
    };
    let scene = MeshScene {
        nodes: vec![SceneNode {
            mesh: Some(0),
            ..Default::default()
        }],
        roots: vec![0],
        meshes: vec![SceneMesh {
            primitives: vec![geometry],
            ..Default::default()
        }],
        units_in_mm: 1.,
        ..Default::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("shape.prc"), write_prc(&scene).unwrap().prc).unwrap();
    let report = run_with_local_home(
        root,
        json!([
            {"tool":"doc_create","args":{"from":"blank"}},
            {"tool":"model_add","args":{"doc":1,"page":1,"path":"shape.prc","rect":[30,30,300,300]}},
            {"tool":"edit_undo","args":{"doc":1}},
            {"tool":"edit_redo","args":{"doc":1}},
            {"tool":"doc_save","args":{"doc":1,"path":"scene.pdf","full":true}},
            {"tool":"doc_open","args":{"path":"scene.pdf"}},
            {"tool":"model_render","args":{"doc":2,"page":1,"width":180,"height":120,"orbit":{"view":"iso","turn":[20,10]}},"out":"view.png"}
        ]),
    );
    assert_eq!(report[1]["undo"], "Add 3D model");
    let image = image::open(root.join("view.png")).unwrap().to_rgb8();
    assert_eq!(image.dimensions(), (180, 120));
    assert!(image.pixels().filter(|p| p[0] < 245).count() > 50);
}
