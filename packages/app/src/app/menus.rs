use rune::{El, FieldMenuRequest, PopupEntry, PopupMenuRequest, Tx};
use rune_kit::{Kit, Menu, MenuEntry, MenuItem};

use super::App;

pub fn on_popup_menu(app: &mut App, request: PopupMenuRequest, tx: &mut Tx) {
    if app.field_menu_request.take().is_some() {
        tx.resolve_field_menu(None);
    }
    app.menu_submenu_path.clear();
    app.popup_menu_request = Some(request);
}

pub fn on_field_menu(app: &mut App, request: FieldMenuRequest, tx: &mut Tx) {
    if app.popup_menu_request.take().is_some() {
        tx.resolve_popup_menu(None);
    }
    app.menu_submenu_path.clear();
    app.field_menu_request = Some(request);
}

pub(super) fn overlays(s: &App, k: &Kit) -> Vec<El> {
    let mut layer = Vec::new();
    if let Some(request) = &s.popup_menu_request {
        let _ = Menu::from_popup_menu(
            "rune-popup-menu",
            request,
            |s: &mut App, picked, tx: &mut Tx| {
                s.popup_menu_request = None;
                s.menu_submenu_path.clear();
                tx.resolve_popup_menu(picked);
            },
        )
        .build(k, &mut layer);
    }
    if let Some(request) = &s.field_menu_request {
        mount_field_menu(s, k, request, &mut layer);
    }
    layer
}

fn mount_field_menu(s: &App, k: &Kit, request: &FieldMenuRequest, layer: &mut Vec<El>) {
    let point = request.point();
    let mut menu = Menu::new("field-menu-fallback")
        .label("文本操作")
        .at(point.x, point.y)
        .open(true)
        .on_close_tx(|s: &mut App, tx: &mut Tx| {
            s.field_menu_request = None;
            s.menu_submenu_path.clear();
            tx.resolve_field_menu(None);
        });
    for entry in map_entries(&s.menu_submenu_path, request.menu().entries(), &[]) {
        menu = match entry {
            MenuEntry::Item(item) => menu.item(*item),
            MenuEntry::Separator => menu.separator(),
            MenuEntry::Label(label) => menu.group_label(label),
            MenuEntry::Custom(element) => menu.custom(element),
        };
    }
    let _ = menu.build(k, layer);
}

fn map_entries(open_path: &[usize], entries: &[PopupEntry], prefix: &[usize]) -> Vec<MenuEntry> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            PopupEntry::Separator => MenuEntry::Separator,
            PopupEntry::Item(item) => {
                let id = item.id().to_owned();
                let mut row = MenuItem::new(item.title())
                    .key(format!("field-menu-fallback-item-{id}"))
                    .disabled(!item.is_enabled());
                if let Some(access_key) = item.access_key_char() {
                    row = row.access_key(access_key);
                }
                if item.is_checked() {
                    row = row.checked(true);
                }
                if let Some(shortcut) = item.key_equivalent_shortcut() {
                    row =
                        row.shortcut(shortcut.menu_keycaps().join(if cfg!(target_os = "macos") {
                            ""
                        } else {
                            "+"
                        }));
                }
                let row = row.on_select_tx(move |s: &mut App, tx: &mut Tx| {
                    s.field_menu_request = None;
                    s.menu_submenu_path.clear();
                    tx.resolve_field_menu(Some(&id));
                });
                MenuEntry::item(row)
            }
            PopupEntry::Submenu {
                title,
                menu,
                enabled,
                ..
            } => {
                let mut path = Vec::with_capacity(prefix.len() + 1);
                path.extend_from_slice(prefix);
                path.push(index);
                let is_open = *enabled && open_path.starts_with(&path);
                let sub_entries = map_entries(open_path, menu.entries(), &path);
                let toggle_path = path.clone();
                let click_path = path;
                let sub_key = toggle_path
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join("-");
                let row = MenuItem::new(title.clone())
                    .key(format!("field-menu-fallback-sub-{sub_key}"))
                    .disabled(!*enabled)
                    .submenu(sub_entries, is_open)
                    .on_submenu(move |s: &mut App, open: bool| {
                        if open {
                            s.menu_submenu_path.clear();
                            s.menu_submenu_path.extend_from_slice(&toggle_path);
                        } else if s.menu_submenu_path.starts_with(&toggle_path) {
                            s.menu_submenu_path.truncate(toggle_path.len() - 1);
                        }
                    })
                    .on_select(move |s: &mut App| {
                        if s.menu_submenu_path.starts_with(&click_path) {
                            s.menu_submenu_path.truncate(click_path.len() - 1);
                        } else {
                            s.menu_submenu_path.clear();
                            s.menu_submenu_path.extend_from_slice(&click_path);
                        }
                    });
                MenuEntry::item(row)
            }
            _ => MenuEntry::Separator,
        })
        .collect()
}
