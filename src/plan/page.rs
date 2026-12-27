use base64::{Engine, engine::general_purpose::STANDARD};

const MARK: &str = include_str!("../../assets/gray-mark.svg");
const REGULAR: &[u8] = include_bytes!("../../assets/GraySans-Regular.woff2");
const SEMIBOLD: &[u8] = include_bytes!("../../assets/GraySans-SemiBold.woff2");

pub const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; font-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub fn signed_in() -> String {
    render(
        "ok",
        "Connected",
        "Gray can use your ChatGPT plan now. You can close this tab.",
    )
}

pub fn failed(message: &str) -> String {
    let message = message.trim();
    let detail = if message.contains("again") {
        message.to_string()
    } else {
        format!("{message} Go back to Gray and connect again.")
    };
    render("error", "Not connected", &detail)
}

fn render(state: &str, title: &str, detail: &str) -> String {
    let (title, detail) = (escape(title), escape(detail));
    let (regular, semibold) = (STANDARD.encode(REGULAR), STANDARD.encode(SEMIBOLD));
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>{title} · Gray</title>
<style>
  @font-face {{ font-family: "Gray Sans"; font-weight: 400; src: url(data:font/woff2;base64,{regular}) format("woff2"); }}
  @font-face {{ font-family: "Gray Sans"; font-weight: 600; src: url(data:font/woff2;base64,{semibold}) format("woff2"); }}
  :root {{ --bg: #121213; --ink: #ebece8; --mute: #9a9b98; --accent: #8ea4ff; --quiet: #5c5d62; color-scheme: dark; }}
  @media (prefers-color-scheme: light) {{
    :root {{ --bg: #f3f4f3; --ink: #17191b; --mute: #5f6366; --accent: #2447d8; --quiet: #a9adb0; color-scheme: light; }}
  }}
  * {{ box-sizing: border-box; margin: 0; }}
  body {{
    min-height: 100vh; overflow: hidden; position: relative;
    display: flex; flex-direction: column; justify-content: space-between;
    padding: clamp(24px, 4vw, 56px);
    background: var(--bg); color: var(--ink);
    font: 400 18px/1.5 "Gray Sans", system-ui, sans-serif;
  }}
  svg {{ display: block; width: 100%; height: auto; }}
  .art {{
    position: absolute; z-index: -1; top: 50%; right: -20vmin; width: 118vmin;
    transform: translateY(-50%); color: var(--quiet);
    -webkit-mask: radial-gradient(circle, #000 34%, transparent 40%) 0 0 / 7px 7px, linear-gradient(100deg, transparent 8%, #000 85%);
    -webkit-mask-composite: source-in;
    mask: radial-gradient(circle, #000 34%, transparent 40%) 0 0 / 7px 7px, linear-gradient(100deg, transparent 8%, #000 85%);
    mask-composite: intersect;
  }}
  .ok .art {{ color: var(--accent); }}
  body {{ isolation: isolate; }}
  .name {{ display: flex; align-items: center; gap: 10px; font-weight: 600; }}
  .name span {{ width: 24px; }}
  h1 {{ font-size: clamp(40px, 6.4vw, 84px); line-height: 1.02; font-weight: 600; letter-spacing: -.03em; }}
  p {{ margin-top: 20px; max-width: 30em; color: var(--mute); text-wrap: pretty; }}
</style>
</head>
<body class="{state}">
<div class="art" aria-hidden="true">{MARK}</div>
<div class="name"><span aria-hidden="true">{MARK}</span>Gray</div>
<main>
  <h1>{title}</h1>
  <p>{detail}</p>
</main>
</body>
</html>
"#
    )
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
