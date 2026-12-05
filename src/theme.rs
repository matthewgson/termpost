use ratatui::style::{Color, Style};

/// A small semantic palette. Each theme maps the colours of its Neovim
/// counterpart onto these slots, so the UI reads like the editor next to it.
#[derive(Clone, Debug)]
pub struct Theme {
    pub bg: Color,       // main background
    pub bg_dark: Color,  // sidebar / inactive
    pub bg_hl: Color,    // cursor line / selection
    pub bg_float: Color, // popups
    pub border: Color,
    pub fg: Color,
    pub fg_dim: Color,
    pub comment: Color,
    pub accent: Color, // primary accent (unread dot, links)
    pub red: Color,
    pub orange: Color,
    pub yellow: Color,
    pub green: Color,
    pub aqua: Color,
    pub blue: Color,
    pub purple: Color,
    // lualine-style mode colours
    pub mode_normal: Color,
    pub mode_insert: Color,
    pub mode_visual: Color,
    pub mode_command: Color,
    pub status_b: Color,
    pub status_c: Color,
    pub status_fg_on_mode: Color,
    pub transparent: bool,
}

fn hex(s: &str) -> Color {
    let s = s.trim_start_matches('#');
    let v = u32::from_str_radix(s, 16).unwrap_or(0x888888);
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub fn parse_hex(s: &str) -> Color {
    hex(s)
}

/// Every built-in colour scheme, in picker order: (name, description).
pub const THEMES: &[(&str, &str)] = &[
    ("gruvbox", "dark, warm retro"),
    ("gruvbox-light", "light, warm retro"),
    ("tokyonight", "night: deep blue"),
    ("tokyonight-storm", "storm: blue-grey"),
    ("tokyonight-moon", "moon: soft violet"),
    ("tokyonight-day", "light"),
    ("catppuccin", "mocha: darkest"),
    ("catppuccin-macchiato", "macchiato: dark"),
    ("catppuccin-frappe", "frappé: muted dark"),
    ("catppuccin-latte", "latte: light"),
    ("kanagawa", "wave: ink and indigo"),
    ("kanagawa-dragon", "dragon: dark, earthy"),
    ("rose-pine", "main: dark, soho vibes"),
    ("rose-pine-moon", "moon: dark violet"),
    ("rose-pine-dawn", "dawn: light"),
    ("nord", "arctic blue-grey"),
    ("everforest", "dark, soft green"),
    ("onedark", "Atom's classic dark"),
    ("dracula", "dark, vivid"),
    ("nightfox", "dark blue, from nightfox.nvim"),
    ("github-dark", "GitHub's dark default"),
    ("solarized-dark", "Solarized dark"),
    ("solarized-light", "Solarized light"),
];

/// bg, bg_dark, bg_hl, bg_float, border, fg, fg_dim, comment, accent,
/// red, orange, yellow, green, aqua, blue, purple,
/// mode normal/insert/visual/command, statusline b, statusline c.
type Spec = [&'static str; 22];

fn spec(name: &str) -> Option<Spec> {
    Some(match name {
        "gruvbox" => [
            "#282828", "#1d2021", "#3c3836", "#32302f", "#504945", "#ebdbb2", "#d5c4a1", "#928374", "#83a598",
            "#fb4934", "#fe8019", "#fabd2f", "#b8bb26", "#8ec07c", "#83a598", "#d3869b",
            "#a89984", "#83a598", "#fabd2f", "#b8bb26", "#504945", "#3c3836",
        ],
        "gruvbox-light" => [
            "#fbf1c7", "#f2e5bc", "#ebdbb2", "#f2e5bc", "#d5c4a1", "#3c3836", "#504945", "#928374", "#076678",
            "#9d0006", "#af3a03", "#b57614", "#79740e", "#427b58", "#076678", "#8f3f71",
            "#7c6f64", "#076678", "#b57614", "#79740e", "#d5c4a1", "#ebdbb2",
        ],
        "tokyonight" => [
            "#1a1b26", "#16161e", "#292e42", "#1f2335", "#3b4261", "#c0caf5", "#a9b1d6", "#565f89", "#7aa2f7",
            "#f7768e", "#ff9e64", "#e0af68", "#9ece6a", "#7dcfff", "#7aa2f7", "#bb9af7",
            "#7aa2f7", "#9ece6a", "#bb9af7", "#e0af68", "#3b4261", "#1f2335",
        ],
        "tokyonight-storm" => [
            "#24283b", "#1f2335", "#292e42", "#1f2335", "#3b4261", "#c0caf5", "#a9b1d6", "#565f89", "#7aa2f7",
            "#f7768e", "#ff9e64", "#e0af68", "#9ece6a", "#7dcfff", "#7aa2f7", "#bb9af7",
            "#7aa2f7", "#9ece6a", "#bb9af7", "#e0af68", "#3b4261", "#1f2335",
        ],
        "tokyonight-moon" => [
            "#222436", "#1e2030", "#2f334d", "#1e2030", "#3b4261", "#c8d3f5", "#828bb8", "#636da6", "#82aaff",
            "#ff757f", "#ff966c", "#ffc777", "#c3e88d", "#86e1fc", "#82aaff", "#c099ff",
            "#82aaff", "#c3e88d", "#c099ff", "#ffc777", "#3b4261", "#1e2030",
        ],
        "tokyonight-day" => [
            "#e1e2e7", "#d0d5e3", "#c4c8da", "#d0d5e3", "#a8aecb", "#3760bf", "#6172b0", "#848cb5", "#2e7de9",
            "#f52a65", "#b15c00", "#8c6c3e", "#587539", "#007197", "#2e7de9", "#9854f1",
            "#2e7de9", "#587539", "#9854f1", "#8c6c3e", "#a8aecb", "#d0d5e3",
        ],
        "catppuccin" => [
            "#1e1e2e", "#181825", "#313244", "#181825", "#45475a", "#cdd6f4", "#bac2de", "#6c7086", "#89b4fa",
            "#f38ba8", "#fab387", "#f9e2af", "#a6e3a1", "#94e2d5", "#89b4fa", "#cba6f7",
            "#89b4fa", "#a6e3a1", "#cba6f7", "#fab387", "#313244", "#181825",
        ],
        "catppuccin-macchiato" => [
            "#24273a", "#1e2030", "#363a4f", "#1e2030", "#494d64", "#cad3f5", "#b8c0e0", "#6e738d", "#8aadf4",
            "#ed8796", "#f5a97f", "#eed49f", "#a6da95", "#8bd5ca", "#8aadf4", "#c6a0f6",
            "#8aadf4", "#a6da95", "#c6a0f6", "#f5a97f", "#363a4f", "#1e2030",
        ],
        "catppuccin-frappe" => [
            "#303446", "#292c3c", "#414559", "#292c3c", "#51576d", "#c6d0f5", "#b5bfe2", "#737994", "#8caaee",
            "#e78284", "#ef9f76", "#e5c890", "#a6d189", "#81c8be", "#8caaee", "#ca9ee6",
            "#8caaee", "#a6d189", "#ca9ee6", "#ef9f76", "#414559", "#292c3c",
        ],
        "catppuccin-latte" => [
            "#eff1f5", "#e6e9ef", "#ccd0da", "#e6e9ef", "#bcc0cc", "#4c4f69", "#5c5f77", "#9ca0b0", "#1e66f5",
            "#d20f39", "#fe640b", "#df8e1d", "#40a02b", "#179299", "#1e66f5", "#8839ef",
            "#1e66f5", "#40a02b", "#8839ef", "#fe640b", "#ccd0da", "#e6e9ef",
        ],
        "kanagawa" => [
            "#1f1f28", "#16161d", "#2a2a37", "#223249", "#54546d", "#dcd7ba", "#c8c093", "#727169", "#7e9cd8",
            "#e46876", "#ffa066", "#e6c384", "#98bb6c", "#7aa89f", "#7e9cd8", "#957fb8",
            "#7e9cd8", "#76946a", "#957fb8", "#c0a36e", "#2a2a37", "#16161d",
        ],
        "kanagawa-dragon" => [
            "#181616", "#0d0c0c", "#282727", "#12120f", "#625e5a", "#c5c9c5", "#a6a69c", "#737c73", "#8ba4b0",
            "#c4746e", "#b6927b", "#c4b28a", "#8a9a7b", "#8ea4a2", "#8ba4b0", "#a292a3",
            "#8ba4b0", "#87a987", "#a292a3", "#c4b28a", "#282727", "#0d0c0c",
        ],
        "rose-pine" => [
            "#191724", "#1f1d2e", "#26233a", "#1f1d2e", "#403d52", "#e0def4", "#908caa", "#6e6a86", "#ebbcba",
            "#eb6f92", "#ebbcba", "#f6c177", "#31748f", "#9ccfd8", "#3e8fb0", "#c4a7e7",
            "#ebbcba", "#31748f", "#c4a7e7", "#f6c177", "#26233a", "#1f1d2e",
        ],
        "rose-pine-moon" => [
            "#232136", "#2a273f", "#393552", "#2a273f", "#44415a", "#e0def4", "#908caa", "#6e6a86", "#ea9a97",
            "#eb6f92", "#ea9a97", "#f6c177", "#3e8fb0", "#9ccfd8", "#569fba", "#c4a7e7",
            "#ea9a97", "#3e8fb0", "#c4a7e7", "#f6c177", "#393552", "#2a273f",
        ],
        "rose-pine-dawn" => [
            "#faf4ed", "#f2e9e1", "#dfdad9", "#fffaf3", "#cecacd", "#575279", "#797593", "#9893a5", "#d7827e",
            "#b4637a", "#d7827e", "#ea9d34", "#286983", "#56949f", "#286983", "#907aa9",
            "#d7827e", "#286983", "#907aa9", "#ea9d34", "#dfdad9", "#f2e9e1",
        ],
        "nord" => [
            "#2e3440", "#242933", "#3b4252", "#3b4252", "#4c566a", "#eceff4", "#d8dee9", "#616e88", "#88c0d0",
            "#bf616a", "#d08770", "#ebcb8b", "#a3be8c", "#8fbcbb", "#81a1c1", "#b48ead",
            "#88c0d0", "#a3be8c", "#b48ead", "#ebcb8b", "#4c566a", "#3b4252",
        ],
        "everforest" => [
            "#2d353b", "#232a2e", "#343f44", "#343f44", "#475258", "#d3c6aa", "#9da9a0", "#7a8478", "#a7c080",
            "#e67e80", "#e69875", "#dbbc7f", "#a7c080", "#83c092", "#7fbbb3", "#d699b6",
            "#a7c080", "#7fbbb3", "#e67e80", "#dbbc7f", "#475258", "#343f44",
        ],
        "onedark" => [
            "#282c34", "#21252b", "#2c313c", "#21252b", "#3e4452", "#abb2bf", "#9da5b4", "#5c6370", "#61afef",
            "#e06c75", "#d19a66", "#e5c07b", "#98c379", "#56b6c2", "#61afef", "#c678dd",
            "#61afef", "#98c379", "#c678dd", "#e5c07b", "#3e4452", "#2c313c",
        ],
        "dracula" => [
            "#282a36", "#21222c", "#44475a", "#21222c", "#44475a", "#f8f8f2", "#e2e2dc", "#6272a4", "#bd93f9",
            "#ff5555", "#ffb86c", "#f1fa8c", "#50fa7b", "#8be9fd", "#bd93f9", "#ff79c6",
            "#bd93f9", "#50fa7b", "#ff79c6", "#ffb86c", "#44475a", "#21222c",
        ],
        "nightfox" => [
            "#192330", "#131a24", "#2b3b51", "#131a24", "#39506d", "#cdcecf", "#aeafb0", "#738091", "#719cd6",
            "#c94f6d", "#f4a261", "#dbc074", "#81b29a", "#63cdcf", "#719cd6", "#9d79d6",
            "#719cd6", "#81b29a", "#9d79d6", "#dbc074", "#39506d", "#131a24",
        ],
        "github-dark" => [
            "#0d1117", "#010409", "#161b22", "#161b22", "#30363d", "#e6edf3", "#c9d1d9", "#8b949e", "#58a6ff",
            "#ff7b72", "#ffa657", "#d29922", "#3fb950", "#39c5cf", "#58a6ff", "#bc8cff",
            "#58a6ff", "#3fb950", "#bc8cff", "#d29922", "#30363d", "#161b22",
        ],
        "solarized-dark" => [
            "#002b36", "#00212b", "#073642", "#073642", "#164552", "#93a1a1", "#839496", "#586e75", "#268bd2",
            "#dc322f", "#cb4b16", "#b58900", "#859900", "#2aa198", "#268bd2", "#d33682",
            "#268bd2", "#859900", "#d33682", "#b58900", "#164552", "#073642",
        ],
        "solarized-light" => [
            "#fdf6e3", "#eee8d5", "#e6dfc8", "#eee8d5", "#d3cbb7", "#586e75", "#657b83", "#93a1a1", "#268bd2",
            "#dc322f", "#cb4b16", "#b58900", "#859900", "#2aa198", "#268bd2", "#d33682",
            "#268bd2", "#859900", "#d33682", "#b58900", "#d3cbb7", "#eee8d5",
        ],
        _ => return None,
    })
}

/// Accept the names Neovim users type: `catppuccin-mocha`, `rose_pine`, `tokyonight-night`…
pub fn canonical(name: &str) -> Option<&'static str> {
    let n = name.trim().to_ascii_lowercase().replace(['_', ' '], "-");
    let n = match n.as_str() {
        "tokyonight-night" | "tokyo-night" => "tokyonight".to_string(),
        "catppuccin-mocha" | "mocha" => "catppuccin".to_string(),
        "rosepine" | "rose-pine-main" => "rose-pine".to_string(),
        "kanagawa-wave" => "kanagawa".to_string(),
        "one-dark" | "onedarkpro" | "one-dark-pro" => "onedark".to_string(),
        "github" | "github-dark-default" => "github-dark".to_string(),
        "solarized" => "solarized-dark".to_string(),
        "gruvbox-dark" => "gruvbox".to_string(),
        "latte" => "catppuccin-latte".to_string(),
        _ => n,
    };
    THEMES.iter().map(|t| t.0).find(|t| *t == n)
}

impl Theme {
    /// The named theme, falling back to gruvbox for unknown names.
    pub fn by_name(name: &str, transparent: bool) -> Theme {
        Self::lookup(name, transparent).unwrap_or_else(|| Self::lookup("gruvbox", transparent).unwrap())
    }

    pub fn lookup(name: &str, transparent: bool) -> Option<Theme> {
        let s = spec(canonical(name)?)?;
        let c = |i: usize| hex(s[i]);
        let light = is_light(c(0));
        Some(Theme {
            bg: c(0),
            bg_dark: c(1),
            bg_hl: c(2),
            bg_float: c(3),
            border: c(4),
            fg: c(5),
            fg_dim: c(6),
            comment: c(7),
            accent: c(8),
            red: c(9),
            orange: c(10),
            yellow: c(11),
            green: c(12),
            aqua: c(13),
            blue: c(14),
            purple: c(15),
            mode_normal: c(16),
            mode_insert: c(17),
            mode_visual: c(18),
            mode_command: c(19),
            status_b: c(20),
            status_c: c(21),
            status_fg_on_mode: if light { c(0) } else { c(1) },
            transparent,
        })
    }

    /// Readable text colour on top of `bg` (event blocks, badges).
    pub fn text_on(&self, bg: Color) -> Color {
        let (dark, light) = if is_light(self.bg) { (self.fg, self.bg) } else { (self.bg_dark, self.fg) };
        if is_light(bg) { dark } else { light }
    }

    pub fn base(&self) -> Style {
        if self.transparent {
            Style::default().fg(self.fg)
        } else {
            Style::default().fg(self.fg).bg(self.bg)
        }
    }

    pub fn side(&self) -> Style {
        if self.transparent {
            Style::default().fg(self.fg)
        } else {
            Style::default().fg(self.fg).bg(self.bg_dark)
        }
    }

    pub fn float(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg_float)
    }

    pub fn dim(&self) -> Style {
        Style::default().fg(self.comment)
    }

    /// Blend `c` toward the background — used for soft event blocks.
    pub fn tint(&self, c: Color, amount: f32) -> Color {
        blend(c, self.bg, amount)
    }
}

pub fn blend(a: Color, b: Color, amount: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let m = |x: u8, y: u8| (x as f32 * amount + y as f32 * (1.0 - amount)).round() as u8;
            Color::Rgb(m(r1, r2), m(g1, g2), m(b1, b2))
        }
        _ => a,
    }
}

/// Perceived luminance, used to pick readable text on coloured blocks.
pub fn is_light(c: Color) -> bool {
    match c {
        Color::Rgb(r, g, b) => (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) > 150.0,
        _ => false,
    }
}

/// Stable colour for an avatar badge, derived from the address.
pub fn avatar_color(t: &Theme, key: &str) -> Color {
    let palette = [t.red, t.orange, t.yellow, t.green, t.aqua, t.blue, t.purple];
    let h = key.bytes().fold(5381u32, |h, c| h.wrapping_mul(33) ^ c as u32);
    palette[(h as usize) % palette.len()]
}
