mod support;
use agentseat::geom::Rect;
use agentseat::uia::{act, render, snapshot, UiNode, UiSnapshot};
use std::time::{Duration, Instant};

fn eventually(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}

fn find<'a>(s: &'a UiSnapshot, kind: &str, name: &str) -> &'a UiNode {
    s.nodes
        .iter()
        .find(|n| n.kind == kind && n.name == name)
        .unwrap_or_else(|| panic!("no {kind} {name:?} in\n{}", render(&s.nodes)))
}

#[test]
fn render_format() {
    let n = UiNode {
        id: 3,
        depth: 1,
        kind: "Button".into(),
        name: "Aperte".into(),
        value: None,
        rect: Rect { x: 20, y: 52, w: 120, h: 30 },
        actions: vec!["invoke"],
        enabled: true,
    };
    let e = UiNode { id: 4, depth: 0, kind: "Edit".into(), name: "".into(), value: Some("oi".into()), actions: vec!["set_value"], enabled: false, ..n.clone() };
    assert_eq!(render(&[n, e]), "  [3] Button \"Aperte\" (20,52 120x30) invoke\n[4] Edit \"\" = \"oi\" (20,52 120x30) set_value [desativado]\n");
}

#[test]
#[ignore = "desktop"]
fn tree_lists_form_controls() {
    let f = support::form::spawn_form("agentseat-form-U1", Rect { x: 100, y: 100, w: 420, h: 260 }, 0);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    assert!(find(&s, "Button", "Aperte").actions.contains(&"invoke"));
    assert!(s.nodes.iter().any(|n| n.kind == "Edit" && n.actions.contains(&"set_value")), "{}", render(&s.nodes));
    assert!(find(&s, "CheckBox", "Marcar").actions.contains(&"toggle"));
    assert!(!s.truncated);
}

#[test]
#[ignore = "desktop"]
fn invoke_button() {
    let f = support::form::spawn_form("agentseat-form-U2", Rect { x: 120, y: 120, w: 420, h: 260 }, 0);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    let id = find(&s, "Button", "Aperte").id;
    act(&s, id, "invoke", None).unwrap();
    assert!(eventually(1000, || f.clicks() == 1), "clicks {}", f.clicks());
}

#[test]
#[ignore = "desktop"]
fn set_value_edit() {
    let f = support::form::spawn_form("agentseat-form-U3", Rect { x: 140, y: 140, w: 420, h: 260 }, 0);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    let id = s.nodes.iter().find(|n| n.kind == "Edit").unwrap().id;
    assert_eq!(s.native_hwnd(id), Some(f.edit_hwnd()));
    act(&s, id, "set_value", Some("valor novo")).unwrap();
    assert!(eventually(1000, || f.edit_text() == "valor novo"), "{:?}", f.edit_text());
}

#[test]
#[ignore = "desktop"]
fn toggle_checkbox() {
    let f = support::form::spawn_form("agentseat-form-U4", Rect { x: 160, y: 160, w: 420, h: 260 }, 0);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    act(&s, find(&s, "CheckBox", "Marcar").id, "toggle", None).unwrap();
    assert!(eventually(1000, || f.checked()));
}

#[test]
#[ignore = "desktop"]
fn stale_element_refused() {
    let f = support::form::spawn_form("agentseat-form-U5", Rect { x: 180, y: 180, w: 420, h: 260 }, 0);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    let id = find(&s, "Button", "Aperte").id;
    f.destroy_button();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(act(&s, id, "invoke", None), Err(format!("elemento {id} não existe mais; chame ui_tree de novo")));
    assert_eq!(act(&s, 999, "invoke", None), Err("elemento 999 não existe".to_string()));
    assert_eq!(f.clicks(), 0);
}

#[test]
#[ignore = "desktop"]
fn big_tree_truncated() {
    let f = support::form::spawn_form("agentseat-form-U6", Rect { x: 60, y: 60, w: 700, h: 900 }, 500);
    let s = snapshot(f.hwnd(), 300, 25).unwrap();
    assert!(s.truncated);
    assert_eq!(s.nodes.len(), 300);
}

#[test]
fn render_escapes_and_cuts() {
    let n = UiNode {
        id: 1,
        depth: 0,
        kind: "Document".into(),
        name: "a\"b".into(),
        value: Some(format!("l1\r\nl2\t{}", "x".repeat(300))),
        rect: Rect { x: 0, y: 0, w: 1, h: 1 },
        actions: vec![],
        enabled: true,
    };
    let out = render(&[n]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with(r#"[1] Document "a\"b" = "l1\r\nl2\t"#), "{out}");
    assert!(out.contains("x…\" (0,0 1x1)"), "{out}");
}
