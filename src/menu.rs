//! The menu bar icon and its menu.

use std::cell::OnceCell;
use std::sync::Arc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSColor,
    NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar,
    NSStatusItem, NSTextField, NSVariableStatusItemLength, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSDictionary, NSMutableAttributedString, NSNotification, NSObject,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, ns_string,
};

use crate::engine::Status;
use crate::rules::{Mode, Verdict};
use crate::worker::{View, Worker};

const MODES: [(Mode, &str); 3] = [
    (Mode::WhileWorking, "While Claude is working"),
    (Mode::Always, "Until I turn it off"),
    (Mode::Never, "Never"),
];
const MOST_NAMES: usize = 5;
const LONGEST_NAME: usize = 40;

/// Where macOS starts the text of a menu item, so the summary lines up with the rest.
const TEXT_LEFT: f64 = 28.0;
const TEXT_RIGHT: f64 = 17.0;
const TEXT_ABOVE_AND_BELOW: f64 = 4.0;
const TEXT_WIDEST: f64 = 270.0;

thread_local! {
    /// Only ever set on the main thread, where all drawing happens.
    static MENU_BAR: OnceCell<Retained<MenuBar>> = const { OnceCell::new() };
}

/// Shows the icon and handles clicks until the app quits.
pub fn run(worker: Arc<Worker>, mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let menu_bar = MenuBar::new(worker, mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*menu_bar)));
    MENU_BAR.with(|cell| {
        let _ = cell.set(menu_bar);
    });
    app.run();
}

/// Redraws the icon. Safe to call from any thread.
pub fn redraw() {
    DispatchQueue::main().exec_async(|| {
        MENU_BAR.with(|cell| {
            if let Some(menu_bar) = cell.get() {
                menu_bar.draw_icon();
            }
        });
    });
}

struct Ivars {
    worker: Arc<Worker>,
    item: Retained<NSStatusItem>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct MenuBar;

    unsafe impl NSObjectProtocol for MenuBar {}

    unsafe impl NSApplicationDelegate for MenuBar {
        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _notification: &NSNotification) {
            self.ivars().worker.stop();
        }
    }

    unsafe impl NSMenuDelegate for MenuBar {
        #[unsafe(method(menuNeedsUpdate:))]
        fn needs_update(&self, menu: &NSMenu) {
            self.fill(menu);
        }
    }

    impl MenuBar {
        #[unsafe(method(chooseMode:))]
        fn choose_mode(&self, item: &NSMenuItem) {
            if let Some((mode, _)) = MODES.get(item.tag() as usize) {
                self.ivars().worker.set_mode(*mode);
            }
        }
    }
);

impl MenuBar {
    fn new(worker: Arc<Worker>, mtm: MainThreadMarker) -> Retained<Self> {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        let this = Self::alloc(mtm).set_ivars(Ivars { worker, item });
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };

        let menu = NSMenu::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(&*this)));
        this.ivars().item.setMenu(Some(&menu));
        this.draw_icon();
        this
    }

    fn draw_icon(&self) {
        let Some(button) = self.ivars().item.button(self.mtm()) else {
            return;
        };
        let view = self.ivars().worker.view();
        let icon = Icon::for_status(view.status.as_ref());
        // Only the headline: the details change without the icon being redrawn.
        let headline = view.status.as_ref().map_or("Ajar is starting", headline);
        let headline = NSString::from_str(headline);
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(icon.symbol()),
            Some(&headline),
        );
        button.setImage(image.as_deref());
        button.setAppearsDisabled(icon == Icon::NormalSleep);
        button.setToolTip(Some(&headline));
    }

    fn fill(&self, menu: &NSMenu) {
        let mtm = self.mtm();
        let view = self.ivars().worker.view();
        menu.removeAllItems();

        let (headline, below) = summary(&view);
        let item = self.item(headline, None);
        item.setView(Some(&text_view(headline, &below, mtm)));
        menu.addItem(&item);

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&NSMenuItem::sectionHeaderWithTitle(
            ns_string!("Stay awake"),
            mtm,
        ));
        for (index, (mode, title)) in MODES.iter().enumerate() {
            let item = self.item(title, Some(sel!(chooseMode:)));
            unsafe { item.setTarget(Some(self)) };
            item.setTag(index as isize);
            item.setState(if *mode == view.mode {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            menu.addItem(&item);
        }

        menu.addItem(&NSMenuItem::separatorItem(mtm));
        menu.addItem(&self.item("Quit Ajar", Some(sel!(terminate:))));
    }

    /// A menu item. Without an action it can't be clicked.
    fn item(&self, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(self.mtm()),
                &NSString::from_str(title),
                action,
                ns_string!(""),
            )
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Icon {
    StaysAwake,
    NormalSleep,
    Attention,
}

impl Icon {
    fn for_status(status: Option<&Status>) -> Self {
        match status {
            Some(s) if s.problem.is_some() || s.verdict.is_limit() => Icon::Attention,
            Some(s) if s.awake => Icon::StaysAwake,
            _ => Icon::NormalSleep,
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            Icon::StaysAwake => "macbook.badge.checkmark",
            Icon::NormalSleep => "macbook",
            Icon::Attention => "macbook.trianglebadge.exclamationmark",
        }
    }
}

fn headline(status: &Status) -> &'static str {
    if status.awake {
        "OK to close the lid"
    } else {
        "Closing the lid will sleep your Mac"
    }
}

fn detail(status: &Status) -> String {
    if let Some(problem) = &status.problem {
        return problem.clone();
    }
    match status.verdict {
        Verdict::Working if status.working.len() > 1 => {
            format!("{} Claude sessions are working", status.working.len())
        }
        Verdict::Working => "Claude is working".to_string(),
        Verdict::JustFinished { secs_left } => {
            let minutes = secs_left.div_ceil(60);
            format!("Claude finished. Normal sleep in {minutes} min")
        }
        Verdict::Always => "Staying awake until you turn it off".to_string(),
        Verdict::NotWorking => "Claude is idle".to_string(),
        Verdict::Never => "Set to never stay awake".to_string(),
        Verdict::LowBattery { percent } => {
            format!("Battery is at {percent}%. Plug in to stay awake")
        }
        Verdict::TooHot => "Your Mac is too hot".to_string(),
    }
}

/// The top of the menu: a headline, and the smaller lines below it.
fn summary(view: &View) -> (&'static str, Vec<String>) {
    let Some(status) = &view.status else {
        return ("Starting…", Vec::new());
    };
    let mut below = vec![detail(status)];
    let names = status.working.iter().take(MOST_NAMES);
    below.extend(names.map(|name| format!("• {}", shorten(name))));
    if status.working.len() > MOST_NAMES {
        below.push(format!("• {} more", status.working.len() - MOST_NAMES));
    }
    if let Some(stop) = &view.last_stop
        && !status.verdict.is_limit()
    {
        below.push(stop.clone());
    }
    (headline(status), below)
}

/// The summary as its own view. macOS draws a normal menu item that can't be
/// clicked very faintly, and this is the text the menu is opened for.
fn text_view(headline: &str, below: &[String], mtm: MainThreadMarker) -> Retained<NSView> {
    let small = NSFont::menuFontOfSize(NSFont::smallSystemFontSize());
    let below: String = below.iter().map(|line| format!("\n{line}")).collect();
    let text = NSMutableAttributedString::from_attributed_nsstring(&styled(
        headline,
        &NSFont::menuFontOfSize(0.0),
        &NSColor::labelColor(),
    ));
    text.appendAttributedString(&styled(&below, &small, &NSColor::secondaryLabelColor()));

    let label = NSTextField::labelWithAttributedString(&text, mtm);
    let size = label.sizeThatFits(NSSize::new(TEXT_WIDEST, f64::MAX));
    label.setFrame(NSRect::new(
        NSPoint::new(TEXT_LEFT, TEXT_ABOVE_AND_BELOW),
        size,
    ));
    let space = NSSize::new(
        TEXT_LEFT + size.width + TEXT_RIGHT,
        size.height + 2.0 * TEXT_ABOVE_AND_BELOW,
    );
    let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, space));
    view.addSubview(&label);
    view
}

fn styled(text: &str, font: &NSFont, colour: &NSColor) -> Retained<NSAttributedString> {
    unsafe {
        let attributes = NSDictionary::<_, AnyObject>::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[font as &AnyObject, colour as &AnyObject],
        );
        NSAttributedString::new_with_attributes(&NSString::from_str(text), &attributes)
    }
}

fn shorten(name: &str) -> String {
    if name.chars().count() <= LONGEST_NAME {
        return name.to_string();
    }
    let start: String = name.chars().take(LONGEST_NAME - 1).collect();
    format!("{}…", start.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(awake: bool, verdict: Verdict, working: &[&str]) -> Status {
        Status {
            awake,
            verdict,
            working: working.iter().map(|s| s.to_string()).collect(),
            problem: None,
        }
    }

    #[test]
    fn the_icon_never_says_awake_when_the_switch_is_off() {
        let failed = Status {
            problem: Some("no permission".to_string()),
            ..status(false, Verdict::Working, &["x"])
        };
        assert_eq!(Icon::for_status(Some(&failed)), Icon::Attention);
        assert_eq!(headline(&failed), "Closing the lid will sleep your Mac");
        assert_eq!(detail(&failed), "no permission");

        let lagging = status(false, Verdict::Working, &["x"]);
        assert_eq!(Icon::for_status(Some(&lagging)), Icon::NormalSleep);
        assert_eq!(Icon::for_status(None), Icon::NormalSleep);

        let fine = status(true, Verdict::Working, &["x"]);
        assert_eq!(Icon::for_status(Some(&fine)), Icon::StaysAwake);
        let low = status(false, Verdict::LowBattery { percent: 9 }, &["x"]);
        assert_eq!(Icon::for_status(Some(&low)), Icon::Attention);
    }

    #[test]
    fn long_lists_and_names_stay_short() {
        let long = "A very long session name that goes on and on and on";
        let view = View {
            mode: Mode::WhileWorking,
            status: Some(status(
                true,
                Verdict::Working,
                &[long, "b", "c", "d", "e", "f", "g"],
            )),
            last_stop: Some("Stopped at 02:14 (battery at 10%)".to_string()),
        };
        let (headline, below) = summary(&view);
        assert_eq!(headline, "OK to close the lid");
        assert_eq!(below[0], "7 Claude sessions are working");
        assert_eq!(below[1], "• A very long session name that goes on a…");
        assert_eq!(below[6], "• 2 more");
        assert_eq!(below[7], "Stopped at 02:14 (battery at 10%)");
    }

    #[test]
    fn countdown_rounds_up_to_whole_minutes() {
        let left = |secs_left| detail(&status(true, Verdict::JustFinished { secs_left }, &[]));
        assert_eq!(left(900), "Claude finished. Normal sleep in 15 min");
        assert_eq!(left(1), "Claude finished. Normal sleep in 1 min");
    }
}
