//! Every key of Pila's config that pila-settings shows: where it is, what it
//! takes and its label. Defaults aren't here: they're
//! `config.example.toml`'s (`crate::example`), as in Pila.
//!
//! `tests/contract.rs` holds this to Pila: each table's keys are the ones
//! `pila --check-config` knows (shown here, or in `Table::hidden`), and each
//! range's ends pass while a step past them fails.

/// The app's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Looks,
    Input,
    Outputs,
    Bindings,
    Rules,
}

/// What a key takes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Bool,
    /// An integer from `min` to `max`.
    Int {
        min: i64,
        max: i64,
    },
    /// A number from `min` to `max`; above `min` only when `above_min`.
    Float {
        min: f64,
        max: f64,
        above_min: bool,
    },
    /// One of these words.
    Choice(&'static [&'static str]),
    /// `#rrggbb`, and `#rrggbbaa` when `alpha`.
    Color {
        alpha: bool,
    },
    /// A string; its own widget where the page needs one (a keyboard
    /// layout, a cursor theme, a glob).
    Text,
    /// Two integers, each from `min` to `max`.
    Pair {
        min: i64,
        max: i64,
    },
    /// An animation: `true` (the example's duration), `false` (off) or
    /// its duration, 1 to 1000 ms.
    Animation,
    /// A workspace, 1 to the config's `workspaces`.
    Workspace,
    /// `button-layout`: "left:right" of minimize, maximize and close.
    ButtonLayout,
}

/// One key of a table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    pub name: &'static str,
    pub kind: Kind,
    /// Its label, in English: the message id the app translates.
    pub label: &'static str,
    /// The page it's on.
    pub page: Page,
}

/// A table of the config: `""` for the top level, `"input.touchpad"` for a
/// nested one; `array` for `[[output]]` and the rules, each item of which
/// takes `keys`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Table {
    pub name: &'static str,
    pub array: bool,
    pub keys: &'static [Key],
    /// The keys Pila takes there that the app leaves to the file, each
    /// with why.
    pub hidden: &'static [(&'static str, &'static str)],
}

impl Table {
    /// The table's path in the config.
    pub fn path(&self) -> Vec<&'static str> {
        self.name.split('.').filter(|p| !p.is_empty()).collect()
    }

    /// One of its keys.
    pub fn key(&self, name: &str) -> Option<&'static Key> {
        self.keys.iter().find(|k| k.name == name)
    }
}

const fn key(name: &'static str, kind: Kind, label: &'static str, page: Page) -> Key {
    Key {
        name,
        kind,
        label,
        page,
    }
}

const BOOL: Kind = Kind::Bool;
const COLOR: Kind = Kind::Color { alpha: false };
const COLOR_ALPHA: Kind = Kind::Color { alpha: true };
const TEXT: Kind = Kind::Text;
const ANIMATION: Kind = Kind::Animation;
const CORNER_RADIUS: Kind = Kind::Int { min: 0, max: 64 };
const POSITION: Kind = Kind::Pair {
    min: -1_000_000,
    max: 1_000_000,
};
const BLOCK_OUT: Kind = Kind::Choice(&["capture"]);

use Page::*;

/// The words `mod` takes, as the app offers them (Pila also takes `logo`,
/// `win` and `control`, the same keys).
pub const MOD_KEYS: &[&str] = &["super", "alt", "ctrl"];

pub const TOP: Table = Table {
    name: "",
    array: false,
    keys: &[
        key("mod", Kind::Choice(MOD_KEYS), "Modifier key", Bindings),
        key("default-bindings", BOOL, "Default shortcuts", Bindings),
        key(
            "workspaces",
            Kind::Int { min: 1, max: 32 },
            "Workspaces",
            Looks,
        ),
        key("corner-radius", CORNER_RADIUS, "Corner radius", Looks),
        key(
            "rounded-corners",
            Kind::Choice(&["top", "all"]),
            "Rounded corners",
            Looks,
        ),
        key(
            "button-layout",
            Kind::ButtonLayout,
            "Title bar buttons",
            Looks,
        ),
        key("gaps", Kind::Int { min: 0, max: 128 }, "Gaps", Looks),
    ],
    hidden: &[
        ("include", "other files: the app edits only the config file"),
        ("terminal", "a command line"),
        ("launcher", "a command line"),
        ("autostart", "command lines"),
        ("tool-configs", "the tools' own look, rarely changed"),
        ("other-gpus", "hardware, read at the next start"),
        ("render-gpu", "hardware, read at the next start"),
        ("direct-scanout", "a troubleshooting switch"),
        ("tearing", "a troubleshooting switch"),
        ("render-late", "a troubleshooting switch"),
        ("environment", "variables: the file's"),
        ("shadow", "a table of its own"),
        ("colors", "a table of its own"),
        ("animations", "a table of its own"),
        ("cursor", "a table of its own"),
        ("overview", "a table of its own"),
        ("xwayland", "Xwayland's start and stop: the file's"),
        ("keyboard", "a table of its own"),
        ("input", "a table of its own"),
        ("output", "a table of its own"),
        ("bindings", "a table of its own"),
        ("gestures", "a table of its own"),
        ("permissions", "a table of its own"),
        ("permission", "a table of its own"),
        ("window-rule", "a table of its own"),
        ("layer-rule", "a table of its own"),
        ("idle", "removed from Pila, still read"),
        ("wallpaper", "removed from Pila, still read"),
    ],
};

pub const COLORS: Table = Table {
    name: "colors",
    array: false,
    keys: &[
        key("background", COLOR, "Background", Looks),
        key("bar", COLOR, "Title bar", Looks),
        key("bar-inactive", COLOR, "Title bar, inactive window", Looks),
        key(
            "bar-urgent",
            COLOR,
            "Title bar, window asking for attention",
            Looks,
        ),
        key("icon", COLOR, "Title and buttons", Looks),
        key(
            "icon-inactive",
            COLOR,
            "Title and buttons, inactive window",
            Looks,
        ),
        key("hover", COLOR, "Button under the pointer", Looks),
        key(
            "hover-icon",
            COLOR,
            "Button's symbol under the pointer",
            Looks,
        ),
        key(
            "close-hover",
            COLOR,
            "Close button under the pointer",
            Looks,
        ),
        key(
            "close-hover-icon",
            COLOR,
            "Close button's symbol under the pointer",
            Looks,
        ),
        key("snap-preview", COLOR_ALPHA, "Snap preview", Looks),
    ],
    hidden: &[],
};

pub const SHADOW: Table = Table {
    name: "shadow",
    array: false,
    keys: &[
        key("enabled", BOOL, "Shadows", Looks),
        key("size", Kind::Int { min: 0, max: 64 }, "Size", Looks),
        key("offset", Kind::Pair { min: -64, max: 64 }, "Offset", Looks),
        key("color", COLOR_ALPHA, "Color", Looks),
        key(
            "inactive-color",
            COLOR_ALPHA,
            "Color, inactive window",
            Looks,
        ),
    ],
    hidden: &[],
};

pub const ANIMATIONS: Table = Table {
    name: "animations",
    array: false,
    keys: &[
        key("enabled", BOOL, "Animations", Looks),
        key(
            "speed",
            Kind::Float {
                min: 0.25,
                max: 4.0,
                above_min: false,
            },
            "Slowness",
            Looks,
        ),
        key("window-open", ANIMATION, "Window opens", Looks),
        key("window-close", ANIMATION, "Window closes", Looks),
        key("minimize", ANIMATION, "Minimize", Looks),
        key("maximize", ANIMATION, "Maximize", Looks),
        key("layer", ANIMATION, "Panels and menus", Looks),
        key("workspace", ANIMATION, "Workspace switch", Looks),
        key("overview", ANIMATION, "Overview", Looks),
        key("hot-corner", ANIMATION, "Hot corner", Looks),
    ],
    hidden: &[],
};

pub const CURSOR: Table = Table {
    name: "cursor",
    array: false,
    keys: &[
        key("theme", TEXT, "Theme", Looks),
        key("size", Kind::Int { min: 8, max: 256 }, "Size", Looks),
        key("shake-to-find", BOOL, "Shake to find", Looks),
        key(
            "shake-magnification",
            Kind::Float {
                min: 1.5,
                max: 5.0,
                above_min: false,
            },
            "Shake magnification",
            Looks,
        ),
        key("hide-when-typing", BOOL, "Hide while typing", Looks),
        key(
            "hide-after-inactive-ms",
            Kind::Int {
                min: 0,
                max: 3_600_000,
            },
            "Hide after (ms without moving)",
            Looks,
        ),
    ],
    hidden: &[],
};

pub const OVERVIEW: Table = Table {
    name: "overview",
    array: false,
    keys: &[
        key("hot-corner", BOOL, "Hot corner", Looks),
        key(
            "hot-corner-position",
            Kind::Choice(&["top-left", "top-right", "bottom-left", "bottom-right"]),
            "Hot corner position",
            Looks,
        ),
        key(
            "hot-corner-pressure",
            Kind::Int { min: 0, max: 2000 },
            "Hot corner pressure",
            Looks,
        ),
        key(
            "hot-corner-delay",
            Kind::Int { min: 0, max: 5000 },
            "Hot corner delay (ms)",
            Looks,
        ),
        key(
            "close-button-position",
            Kind::Choice(&["top-left", "top-center", "top-right"]),
            "Close button in the overview",
            Looks,
        ),
    ],
    hidden: &[],
};

pub const KEYBOARD: Table = Table {
    name: "keyboard",
    array: false,
    keys: &[
        key("layout", TEXT, "Layouts", Input),
        key("variant", TEXT, "Variants", Input),
        key("model", TEXT, "Model", Input),
        key("options", TEXT, "Options", Input),
        key(
            "repeat-delay",
            Kind::Int {
                min: 0,
                max: 10_000,
            },
            "Repeat delay (ms)",
            Input,
        ),
        key(
            "repeat-rate",
            Kind::Int { min: 0, max: 1000 },
            "Repeat rate (per second)",
            Input,
        ),
        key("numlock", BOOL, "Num Lock on at start", Input),
    ],
    hidden: &[],
};

pub const INPUT: Table = Table {
    name: "input",
    array: false,
    keys: &[key(
        "wheel-binding-cooldown",
        Kind::Int { min: 0, max: 1000 },
        "Pause between wheel shortcuts (ms)",
        Input,
    )],
    hidden: &[
        ("touchpad", "a table of its own"),
        ("mouse", "a table of its own"),
        ("trackpoint", "a table of its own"),
    ],
};

/// The keys every pointing device's table takes.
const POINTER_KEYS: &[Key] = &[
    key("natural-scroll", BOOL, "Natural scrolling", Input),
    key(
        "accel-speed",
        Kind::Float {
            min: -1.0,
            max: 1.0,
            above_min: false,
        },
        "Pointer speed",
        Input,
    ),
    key(
        "accel-profile",
        Kind::Choice(&["adaptive", "flat"]),
        "Acceleration",
        Input,
    ),
    key("left-handed", BOOL, "Left-handed", Input),
    key("tap", BOOL, "Tap to click", Input),
    key("disable-while-typing", BOOL, "Off while typing", Input),
    key(
        "disable-while-trackpointing",
        BOOL,
        "Off while the trackpoint is used",
        Input,
    ),
    key(
        "disable-on-external-mouse",
        BOOL,
        "Off while a mouse is plugged in",
        Input,
    ),
    key(
        "click-method",
        Kind::Choice(&["button-areas", "clickfinger"]),
        "Click method",
        Input,
    ),
    key(
        "middle-emulation",
        BOOL,
        "Middle click by both buttons",
        Input,
    ),
    key(
        "scroll-method",
        Kind::Choice(&["two-finger", "edge", "on-button-down", "no-scroll"]),
        "Scroll method",
        Input,
    ),
    key(
        "scroll-button",
        Kind::Int {
            min: 0,
            max: u32::MAX as i64,
        },
        "Scroll button",
        Input,
    ),
    key(
        "scroll-factor",
        Kind::Float {
            min: 0.0,
            max: 10.0,
            above_min: true,
        },
        "Scroll speed",
        Input,
    ),
];

pub const TOUCHPAD: Table = Table {
    name: "input.touchpad",
    array: false,
    keys: POINTER_KEYS,
    hidden: &[],
};

pub const MOUSE: Table = Table {
    name: "input.mouse",
    array: false,
    keys: POINTER_KEYS,
    hidden: &[],
};

pub const TRACKPOINT: Table = Table {
    name: "input.trackpoint",
    array: false,
    keys: POINTER_KEYS,
    hidden: &[],
};

pub const OUTPUT: Table = Table {
    name: "output",
    array: true,
    keys: &[
        key("name", TEXT, "Monitor", Outputs),
        key("enabled", BOOL, "On", Outputs),
        key("mode", TEXT, "Resolution and refresh rate", Outputs),
        key(
            "scale",
            Kind::Float {
                min: 0.5,
                max: 8.0,
                above_min: false,
            },
            "Scale",
            Outputs,
        ),
        key(
            "transform",
            Kind::Choice(&[
                "normal",
                "90",
                "180",
                "270",
                "flipped",
                "flipped-90",
                "flipped-180",
                "flipped-270",
            ]),
            "Rotation",
            Outputs,
        ),
        key("position", POSITION, "Position", Outputs),
        key("primary", BOOL, "Primary", Outputs),
        key("adaptive-sync", BOOL, "Variable refresh rate", Outputs),
    ],
    hidden: &[],
};

pub const PERMISSIONS: Table = Table {
    name: "permissions",
    array: false,
    keys: &[
        key(
            "enforce",
            BOOL,
            "Ask before a program captures the screen",
            Rules,
        ),
        key(
            "indicator",
            BOOL,
            "Show while the screen is captured",
            Rules,
        ),
        key(
            "tray",
            BOOL,
            "Tray icon while the screen is captured",
            Rules,
        ),
    ],
    hidden: &[],
};

pub const PERMISSION: Table = Table {
    name: "permission",
    array: true,
    keys: &[
        key("executable", TEXT, "Program", Rules),
        key(
            "access",
            Kind::Choice(&["allow", "ask", "deny"]),
            "Screen capture",
            Rules,
        ),
    ],
    hidden: &[],
};

pub const WINDOW_RULE: Table = Table {
    name: "window-rule",
    array: true,
    keys: &[
        key("app-id", TEXT, "App id", Rules),
        key("title", TEXT, "Title", Rules),
        key("tag", TEXT, "Tag", Rules),
        key(
            "open-on-workspace",
            Kind::Workspace,
            "Open on workspace",
            Rules,
        ),
        key("open-on-output", TEXT, "Open on monitor", Rules),
        key("open-focused", BOOL, "Focus when opened", Rules),
        key("open-maximized", BOOL, "Open maximized", Rules),
        key("open-fullscreen", BOOL, "Open fullscreen", Rules),
        key(
            "size",
            Kind::Pair { min: 1, max: 16384 },
            "Size when opened",
            Rules,
        ),
        key("position", POSITION, "Position when opened", Rules),
        key("always-on-top", BOOL, "Always on top", Rules),
        key("all-workspaces", BOOL, "On all workspaces", Rules),
        key("title-bar", BOOL, "Title bar", Rules),
        key("animations", BOOL, "Animations", Rules),
        key("shadow", BOOL, "Shadow", Rules),
        key("blur", BOOL, "Blur behind", Rules),
        key("popup-blur", BOOL, "Blur behind menus", Rules),
        key("corner-radius", CORNER_RADIUS, "Corner radius", Rules),
        key(
            "popup-corner-radius",
            CORNER_RADIUS,
            "Menus' corner radius",
            Rules,
        ),
        key(
            "opacity",
            Kind::Float {
                min: 0.1,
                max: 1.0,
                above_min: false,
            },
            "Opacity",
            Rules,
        ),
        key(
            "block-out-from",
            BLOCK_OUT,
            "Hidden from screen captures",
            Rules,
        ),
    ],
    hidden: &[],
};

pub const LAYER_RULE: Table = Table {
    name: "layer-rule",
    array: true,
    keys: &[
        key("namespace", TEXT, "Namespace", Rules),
        key("animations", BOOL, "Animations", Rules),
        key("blur", BOOL, "Blur behind", Rules),
        key(
            "opacity",
            Kind::Float {
                min: 0.1,
                max: 1.0,
                above_min: false,
            },
            "Opacity",
            Rules,
        ),
        key(
            "block-out-from",
            BLOCK_OUT,
            "Hidden from screen captures",
            Rules,
        ),
    ],
    hidden: &[],
};

/// Every table the app knows, the top level first.
pub const TABLES: &[Table] = &[
    TOP,
    COLORS,
    SHADOW,
    ANIMATIONS,
    CURSOR,
    OVERVIEW,
    KEYBOARD,
    INPUT,
    TOUCHPAD,
    MOUSE,
    TRACKPOINT,
    OUTPUT,
    PERMISSIONS,
    PERMISSION,
    WINDOW_RULE,
    LAYER_RULE,
];

/// The tables the app shows no list of keys for: those whose keys are the
/// user's own (variables, key combos and gestures, which have pages of their
/// own), Xwayland's, and the removed ones Pila still reads.
pub const UNLISTED_TABLES: &[&str] = &[
    "environment",
    "bindings",
    "gestures",
    "xwayland",
    "idle",
    "wallpaper",
];

/// A table by its name.
pub fn table(name: &str) -> Option<&'static Table> {
    TABLES.iter().find(|t| t.name == name)
}
