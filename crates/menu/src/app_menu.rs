//! The last touches to the menu bar Rune makes, so it reads as Electron's did: Services, Bring
//! All to Front and the list of windows go, and macOS adds its own items as it did to the old one.
use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::Sel, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::NSString;
use std::sync::atomic::{AtomicBool, Ordering};

fn items(menu: &NSMenu) -> Vec<Retained<NSMenuItem>> {
    (0..menu.numberOfItems())
        .filter_map(|i| menu.itemAtIndex(i))
        .collect()
}

fn top_menu(root: &NSMenu, title: &str) -> Option<(Retained<NSMenuItem>, Retained<NSMenu>)> {
    let title = NSString::from_str(title);
    items(root).into_iter().find_map(|item| {
        let sub = item.submenu()?;
        (sub.title() == title).then_some((item, sub))
    })
}

fn acts(item: &NSMenuItem, action: Sel) -> bool {
    item.action() == Some(action)
}

/// Does nothing until Rune has made the whole bar, and nothing again once it has done its work.
pub fn tidy_menu_bar() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(root) = app.mainMenu() else { return };
    let (Some((_, edit)), Some((_, view)), Some((window_top, window))) = (
        top_menu(&root, "Edit"),
        top_menu(&root, "View"),
        top_menu(&root, "Window"),
    ) else {
        return;
    };
    // Rune's standard Window items are the last to arrive.
    let Some(front) = items(&window)
        .into_iter()
        .find(|i| acts(i, sel!(arrangeInFront:)))
    else {
        return;
    };

    // App menu: drop Services (app-menu.ts has none).
    let services = app.servicesMenu();
    if let Some(menu) = root.itemAtIndex(0).and_then(|i| i.submenu()) {
        if let Some(item) = items(&menu)
            .into_iter()
            .find(|i| services.is_some() && i.submenu() == services)
        {
            menu.removeItem(&item);
        }
    }
    app.setServicesMenu(None);

    // macOS adds what follows Select All itself, further down.
    if let Some(select_all) = items(&edit).into_iter().find(|i| acts(i, sel!(selectAll:))) {
        let after = edit.indexOfItem(&select_all) + 1;
        while edit.numberOfItems() > after {
            edit.removeItemAtIndex(after);
        }
    }

    // Electron's "CommandOrControl+Plus", which AppKit fits to the keyboard: `⌘!` on a Swiss German
    // one, as in the old app.
    if let Some(zoom_in) = items(&view)
        .into_iter()
        .find(|i| i.title().to_string() == "Zoom In")
    {
        zoom_in.setKeyEquivalent(&NSString::from_str("+"));
    }
    // AppKit's own action gets the Globe key.
    if let Some(fs) = items(&view)
        .into_iter()
        .find(|i| i.title().to_string() == "Toggle Full Screen")
    {
        unsafe {
            fs.setTarget(None);
            fs.setAction(Some(sel!(toggleFullScreen:)));
        }
    }

    // A menu of its own, with AppKit listing the windows in one nobody sees: it would add every
    // new window to a menu it once listed them in.
    // The separator before Bring All to Front, and all from there on, stay behind.
    let mut keep = items(&window);
    keep.truncate((window.indexOfItem(&front) - 1).max(0) as usize);
    window.removeAllItems();
    let fresh_window = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Window"));
    for item in keep {
        fresh_window.addItem(&item);
    }
    window_top.setSubmenu(Some(&fresh_window));
    let detached = NSMenu::new(mtm);
    app.setWindowsMenu(Some(&detached));

    // A new bar makes macOS add AutoFill, Start Dictation…, Emoji & Symbols, the Globe key and
    // Close All.
    let tops = items(&root);
    root.removeAllItems();
    let fresh_root = NSMenu::new(mtm);
    for top in tops {
        fresh_root.addItem(&top);
    }
    app.setMainMenu(Some(&fresh_root));
    DONE.store(true, Ordering::Relaxed);
}
