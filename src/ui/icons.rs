//! Icons that rune-kit doesn't have, on its 16 point grid.

use rune::Icon;

macro_rules! stroked {
    ($name:ident, $id:literal, $path:literal) => {
        pub static $name: Icon = Icon {
            name: concat!("nexus-", $id),
            view: 16.0,
            body: concat!(
                "<path d=\"",
                $path,
                "\" stroke=\"currentColor\" stroke-width=\"1.2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/>"
            ),
        };
    };
}

stroked!(MAIL, "mail", "M2.5 4H13.5V12H2.5ZM2.5 4.5L8 8.75L13.5 4.5");
stroked!(
    SETTINGS,
    "settings",
    "M3 5H7.5M10.5 5H13M3 11H5.5M8.5 11H13M9 3.5V6.5M7 9.5V12.5"
);
stroked!(TERMINAL, "terminal", "M3 4.5L6.5 8L3 11.5M8 11.5H13");
stroked!(LOGS, "logs", "M3 4H13M3 8H13M3 12H9");
stroked!(PLAY, "play", "M5 3.5V12.5L12.5 8Z");
stroked!(STOP, "stop", "M4.5 4.5H11.5V11.5H4.5Z");
stroked!(
    TRASH,
    "trash",
    "M3 4.5H13M6.5 4.5V3H9.5V4.5M4.5 4.5L5 13H11L11.5 4.5"
);
stroked!(
    EXTERNAL,
    "external",
    "M9.5 3H13V6.5M13 3L8 8M7 3.5H3.5V12.5H12.5V9"
);
stroked!(
    PLUG,
    "plug",
    "M6 2.5V5.5M10 2.5V5.5M4.5 5.5H11.5V7.5A3.5 3.5 0 0 1 4.5 7.5ZM8 11V13.5"
);
stroked!(BESIDE, "beside", "M2.5 3.5H13.5V12.5H2.5ZM8 3.5V12.5");
stroked!(BELOW, "below", "M2.5 3.5H13.5V12.5H2.5ZM2.5 8H13.5");
stroked!(DOWN, "down", "M8 3V12.5M4.5 9L8 12.5L11.5 9");
