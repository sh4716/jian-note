//! Crisp pure-SVG vector icons (zero external files, zero emoji font dependencies).

use iced::widget::svg;
use iced::Length;

pub fn app_svg_icon<'a>(paused: bool, size: f32) -> svg::Svg<'a> {
    let (bg, border, fold, bar, line, dot) = if paused {
        ("#E2E8F0", "#64748B", "#CBD5E1", "#94A3B8", "#64748B", "#EF4444")
    } else {
        ("#FDE68A", "#D97706", "#F59E0B", "#F59E0B", "#92400E", "#16A34A")
    };
    let data = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
  <path d="M12 6 H50 A6 6 0 0 1 56 12 V43 L43 56 H12 A6 6 0 0 1 6 50 V12 A6 6 0 0 1 12 6 Z"
        fill="{bg}" stroke="{border}" stroke-width="3"/>
  <path d="M43 56 V45 A2 2 0 0 1 45 43 H56 Z" fill="{fold}"/>
  <rect x="14" y="16" width="30" height="5" rx="2.5" fill="{bar}"/>
  <rect x="14" y="28" width="34" height="4.5" rx="2.2" fill="{line}"/>
  <rect x="14" y="38" width="26" height="4.5" rx="2.2" fill="{line}"/>
  <circle cx="52" cy="12" r="9.5" fill="#FFFFFF"/>
  <circle cx="52" cy="12" r="6.8" fill="{dot}"/>
</svg>"##
    );
    svg::Svg::new(svg::Handle::from_memory(data.into_bytes()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}

pub fn ui_svg_icon<'a>(name: &str, color: &str, size: f32) -> svg::Svg<'a> {
    let body = match name {
        "pin" => format!(
            r##"<g transform="translate(12,12) rotate(45)">
  <polygon points="-4,-8 4,-8 3,-1 6,2 -6,2 -3,-1" fill="none" stroke="{color}" stroke-width="1.8" stroke-linejoin="round"/>
  <line x1="0" y1="2" x2="0" y2="9" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
</g>"##
        ),
        "pin_filled" => format!(
            r##"<g transform="translate(12,12) rotate(45)">
  <polygon points="-4,-8 4,-8 3,-1 6,2 -6,2 -3,-1" fill="{color}" stroke="{color}" stroke-width="1.5" stroke-linejoin="round"/>
  <line x1="0" y1="2" x2="0" y2="9" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
</g>"##
        ),
        "alarm" => format!(
            r##"<circle cx="12" cy="13" r="7.2" fill="none" stroke="{color}" stroke-width="1.8"/>
<line x1="4.5" y1="6.2" x2="7.5" y2="3.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="19.5" y1="6.2" x2="16.5" y2="3.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="7.5" y1="19.5" x2="5.8" y2="21.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="16.5" y1="19.5" x2="18.2" y2="21.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<polyline points="12,9 12,13 15.2,14.5" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        "alarm_active" => format!(
            r##"<circle cx="12" cy="13" r="7.2" fill="none" stroke="{color}" stroke-width="1.8"/>
<line x1="4.5" y1="6.2" x2="7.5" y2="3.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="19.5" y1="6.2" x2="16.5" y2="3.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="7.5" y1="19.5" x2="5.8" y2="21.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<line x1="16.5" y1="19.5" x2="18.2" y2="21.5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<polyline points="12,9 12,13 15.2,14.5" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>
<circle cx="19" cy="5.5" r="3.6" fill="#EF4444"/>"##
        ),
        "opacity" => format!(
            r##"<circle cx="12" cy="12" r="8.2" fill="none" stroke="{color}" stroke-width="1.8"/>
<path d="M12 3.8 A8.2 8.2 0 0 0 12 20.2 Z" fill="{color}"/>"##
        ),
        "palette" => format!(
            r##"<path d="M12 3.5 C17.5 3.5 21 7.2 20.6 11.8 C20.3 14.5 18.2 15.3 16.3 15.3 C14.6 15.3 13.8 16.3 14.3 17.8 C14.9 19.4 13.6 20.5 11.5 20.5 C6 20.5 3.5 16.6 3.5 12 C3.5 7 7 3.5 12 3.5 Z" fill="none" stroke="{color}" stroke-width="1.7"/>
<circle cx="8.4" cy="8.8" r="1.4" fill="{color}"/>
<circle cx="12.6" cy="7.5" r="1.4" fill="{color}"/>
<circle cx="16.2" cy="10.2" r="1.4" fill="{color}"/>
<circle cx="8.2" cy="14" r="1.4" fill="{color}"/>"##
        ),
        "pause" => format!(
            r##"<rect x="6.5" y="5" width="3.8" height="14" rx="1.4" fill="{color}"/>
<rect x="13.7" y="5" width="3.8" height="14" rx="1.4" fill="{color}"/>"##
        ),
        "play" => format!(
            r##"<polygon points="7,5 19,12 7,19" fill="{color}" stroke="{color}" stroke-width="1.5" stroke-linejoin="round"/>"##
        ),
        "settings" => format!(
            r##"<circle cx="12" cy="12" r="3.2" fill="none" stroke="{color}" stroke-width="1.8"/>
<path d="M12 3v2.2M12 18.8V21M4.2 7.5l1.9 1.1M17.9 15.4l1.9 1.1M3 12h2.2M18.8 12H21M4.2 16.5l1.9-1.1M17.9 8.6l1.9-1.1" stroke="{color}" stroke-width="2" stroke-linecap="round"/>
<circle cx="12" cy="12" r="6.8" fill="none" stroke="{color}" stroke-width="1.7"/>"##
        ),
        "minimize" => format!(
            r##"<line x1="5" y1="12.5" x2="19" y2="12.5" stroke="{color}" stroke-width="2.2" stroke-linecap="round"/>"##
        ),
        "close" => format!(
            r##"<line x1="6" y1="6" x2="18" y2="18" stroke="{color}" stroke-width="2.1" stroke-linecap="round"/>
<line x1="18" y1="6" x2="6" y2="18" stroke="{color}" stroke-width="2.1" stroke-linecap="round"/>"##
        ),
        "note" => format!(
            r##"<path d="M5 3.5 H19 V15.8 L14.8 20.5 H5 Z" fill="none" stroke="{color}" stroke-width="1.7" stroke-linejoin="round"/>
<polyline points="14.8,20.5 14.8,15.8 19,15.8" fill="none" stroke="{color}" stroke-width="1.7" stroke-linejoin="round"/>
<line x1="8" y1="9" x2="16" y2="9" stroke="{color}" stroke-width="1.7" stroke-linecap="round"/>
<line x1="8" y1="13" x2="14" y2="13" stroke="{color}" stroke-width="1.7" stroke-linecap="round"/>"##
        ),
        "todo" => format!(
            r##"<rect x="4" y="4" width="16" height="16" rx="3" fill="none" stroke="{color}" stroke-width="1.8"/>
<polyline points="7.5,12.2 10.6,15.4 16.8,8.6" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        "popout" => format!(
            r##"<path d="M11.5 5.5 H5.5 V18.5 H18.5 V12.5" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>
<line x1="11" y1="13" x2="19" y2="5" stroke="{color}" stroke-width="1.8" stroke-linecap="round"/>
<polyline points="13.5,5 19,5 19,10.5" fill="none" stroke="{color}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"##
        ),
        "more" => format!(
            r##"<circle cx="5.5" cy="12" r="1.9" fill="{color}"/>
<circle cx="12" cy="12" r="1.9" fill="{color}"/>
<circle cx="18.5" cy="12" r="1.9" fill="{color}"/>"##
        ),
        "more_active" => format!(
            r##"<circle cx="5.5" cy="12" r="1.9" fill="{color}"/>
<circle cx="12" cy="12" r="1.9" fill="{color}"/>
<circle cx="18.5" cy="12" r="1.9" fill="{color}"/>
<circle cx="19.5" cy="5.5" r="3.2" fill="#EF4444"/>"##
        ),
        _ => format!(r##"<circle cx="12" cy="12" r="5" fill="{color}"/>"##),
    };

    let data = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{body}</svg>"##
    );
    svg::Svg::new(svg::Handle::from_memory(data.into_bytes()))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}
