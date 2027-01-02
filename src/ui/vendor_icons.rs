use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use cpui::{Bitmap, Color, Rect, Style, Ui};

/// Embedded 36×36 transparent PNG vendor/tool marks rasterized from `modelicons` (MIT)
/// and local `piwin` brand marks (`antigravity`, `kiro`, `piwin`).
struct VendorAsset {
    png: &'static [u8],
    mono: bool,
    tint_hex: u32,
}

macro_rules! vendor_asset {
    ($file:expr, mono, $hex:expr) => {
        VendorAsset {
            png: include_bytes!(concat!("../../assets/vendors/", $file)),
            mono: true,
            tint_hex: $hex,
        }
    };
    ($file:expr, color, $hex:expr) => {
        VendorAsset {
            png: include_bytes!(concat!("../../assets/vendors/", $file)),
            mono: false,
            tint_hex: $hex,
        }
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VendorIcon {
    Antigravity,
    Anthropic,
    Claude,
    OpenAI,
    Codex,
    Gemini,
    Google,
    DeepSeek,
    Xai,
    Grok,
    Devin,
    Cursor,
    Cline,
    RooCode,
    CherryStudio,
    OpenCode,
    OpenClaw,
    OpenRouter,
    Kimi,
    Moonshot,
    Minimax,
    Qwen,
    Alibaba,
    Zhipu,
    Zai,
    Mimo,
    Trae,
    Copilot,
    Qoder,
    CodeBuddy,
    Ollama,
    LmStudio,
    Vertex,
    Azure,
    Bedrock,
    NewApi,
    Kiro,
    Piwin,
}

impl VendorIcon {
    fn asset(self) -> VendorAsset {
        match self {
            Self::Antigravity => vendor_asset!("antigravity.png", color, 0x4285f4),
            Self::Anthropic => vendor_asset!("anthropic.png", mono, 0xd97757),
            Self::Claude => vendor_asset!("claude.png", color, 0xd97757),
            Self::OpenAI => vendor_asset!("openai.png", mono, 0x10a37f),
            Self::Codex => vendor_asset!("codex.png", color, 0x10a37f),
            Self::Gemini => vendor_asset!("gemini.png", color, 0x4285f4),
            Self::Google => vendor_asset!("google.png", color, 0x4285f4),
            Self::DeepSeek => vendor_asset!("deepseek.png", color, 0x4d6bfe),
            Self::Xai => vendor_asset!("xai.png", mono, 0x64748b),
            Self::Grok => vendor_asset!("grok.png", mono, 0x64748b),
            Self::Devin => vendor_asset!("devin.png", color, 0x2563eb),
            Self::Cursor => vendor_asset!("cursor.png", mono, 0x64748b),
            Self::Cline => vendor_asset!("cline.png", mono, 0x64748b),
            Self::RooCode => vendor_asset!("roocode.png", mono, 0x64748b),
            Self::CherryStudio => vendor_asset!("cherrystudio.png", color, 0xe85d75),
            Self::OpenCode => vendor_asset!("opencode.png", mono, 0x64748b),
            Self::OpenClaw => vendor_asset!("openclaw.png", color, 0xe11d48),
            Self::OpenRouter => vendor_asset!("openrouter.png", mono, 0x6366f1),
            Self::Kimi => vendor_asset!("kimi.png", color, 0x2563eb),
            Self::Moonshot => vendor_asset!("moonshot.png", mono, 0x64748b),
            Self::Minimax => vendor_asset!("minimax.png", color, 0xf23f5d),
            Self::Qwen => vendor_asset!("qwen.png", color, 0x6a4df4),
            Self::Alibaba => vendor_asset!("alibaba.png", color, 0xff6a00),
            Self::Zhipu => vendor_asset!("zhipu.png", color, 0x3859ff),
            Self::Zai => vendor_asset!("zai.png", mono, 0x3859ff),
            Self::Mimo => vendor_asset!("mimo.png", mono, 0xff6700),
            Self::Trae => vendor_asset!("trae.png", color, 0x10b981),
            Self::Copilot => vendor_asset!("copilot.png", mono, 0x0969da),
            Self::Qoder => vendor_asset!("qoder.png", color, 0x22c55e),
            Self::CodeBuddy => vendor_asset!("codebuddy.png", color, 0x2563eb),
            Self::Ollama => vendor_asset!("ollama.png", mono, 0x64748b),
            Self::LmStudio => vendor_asset!("lmstudio.png", color, 0x3b82f6),
            Self::Vertex => vendor_asset!("vertex.png", color, 0x4285f4),
            Self::Azure => vendor_asset!("azure.png", color, 0x0078d4),
            Self::Bedrock => vendor_asset!("bedrock.png", color, 0x475569),
            Self::NewApi => vendor_asset!("newapi.png", color, 0x4f46e5),
            Self::Kiro => vendor_asset!("kiro.png", color, 0x9046ff),
            Self::Piwin => vendor_asset!("piwin.png", color, 0x4f46e5),
        }
    }

    pub fn bar_color(self) -> Color {
        Color::hex(self.asset().tint_hex)
    }

    fn bitmap(self, mono_tint: Color) -> Option<Bitmap> {
        let asset = self.asset();
        if !asset.mono {
            static COLOR_CACHE: OnceLock<Mutex<HashMap<VendorIcon, Option<Bitmap>>>> =
                OnceLock::new();
            let cache = COLOR_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
            if let Ok(g) = cache.lock() {
                if let Some(opt) = g.get(&self) {
                    return opt.clone();
                }
            }
            let bmp = Bitmap::from_png(asset.png).ok();
            if let Ok(mut g) = cache.lock() {
                g.insert(self, bmp.clone());
            }
            return bmp;
        }

        let r = (mono_tint.r.clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (mono_tint.g.clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (mono_tint.b.clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = (mono_tint.a.clamp(0.0, 1.0) * 255.0).round() as u8;
        let key = (self, [r, g, b, a]);

        static MONO_CACHE: OnceLock<Mutex<HashMap<(VendorIcon, [u8; 4]), Option<Bitmap>>>> =
            OnceLock::new();
        let cache = MONO_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(opt) = guard.get(&key) {
                return opt.clone();
            }
        }
        let base = Bitmap::from_png(asset.png).ok()?;
        let (w, h) = base.size();
        let src = base.rgba();
        let mut out = Vec::with_capacity(src.len());
        for px in src.as_chunks::<4>().0 {
            let out_a = ((u16::from(px[3]) * u16::from(a) + 127) / 255) as u8;
            out.extend_from_slice(&[r, g, b, out_a]);
        }
        let tinted = Bitmap::from_rgba(w, h, out);
        if let Ok(mut guard) = cache.lock() {
            if guard.len() > 96 {
                guard.clear();
            }
            guard.insert(key, tinted.clone());
        }
        tinted
    }
}

pub fn resolve_tool_icon(source_id: &str) -> Option<VendorIcon> {
    let s = source_id.trim().to_ascii_lowercase();
    if s.starts_with("domain:") {
        return Some(VendorIcon::NewApi);
    }
    if s.contains("antigravity") {
        Some(VendorIcon::Antigravity)
    } else if s.contains("piwin") {
        Some(VendorIcon::Piwin)
    } else if s.contains("claude") {
        Some(VendorIcon::Claude)
    } else if s.contains("codex") {
        Some(VendorIcon::Codex)
    } else if s.contains("gemini") {
        Some(VendorIcon::Gemini)
    } else if s.contains("cursor") {
        Some(VendorIcon::Cursor)
    } else if s.contains("cline") {
        Some(VendorIcon::Cline)
    } else if s.contains("roo") {
        Some(VendorIcon::RooCode)
    } else if s.contains("cherry") {
        Some(VendorIcon::CherryStudio)
    } else if s.contains("opencode") {
        Some(VendorIcon::OpenCode)
    } else if s.contains("openclaw") {
        Some(VendorIcon::OpenClaw)
    } else if s.contains("devin") {
        Some(VendorIcon::Devin)
    } else if s.contains("grok") {
        Some(VendorIcon::Grok)
    } else if s.contains("kimi") {
        Some(VendorIcon::Kimi)
    } else if s.contains("kiro") {
        Some(VendorIcon::Kiro)
    } else if s.contains("qoder") {
        Some(VendorIcon::Qoder)
    } else if s.contains("codebuddy") || s.contains("workbuddy") {
        Some(VendorIcon::CodeBuddy)
    } else if s.contains("trae") {
        Some(VendorIcon::Trae)
    } else if s.contains("copilot") {
        Some(VendorIcon::Copilot)
    } else if s.contains("lmstudio") {
        Some(VendorIcon::LmStudio)
    } else if s.contains("ollama") {
        Some(VendorIcon::Ollama)
    } else {
        None
    }
}

pub fn resolve_model_icon(provider: &str, model: &str) -> Option<VendorIcon> {
    let m = model.trim().to_ascii_lowercase();
    let p = provider.trim().to_ascii_lowercase();

    // Check model family first so proxied models (e.g. `yorick/gemini-4-neon`,
    // `codex/gpt-6.3-astra`) show the real model vendor icon.
    if m.contains("claude") || m.contains("opus") || m.contains("sonnet") || m.contains("haiku") || m.contains("fable") {
        return Some(VendorIcon::Claude);
    }
    if m.contains("gemini") || m.contains("gemma") || m.contains("palm") {
        return Some(VendorIcon::Gemini);
    }
    if m.contains("deepseek") {
        return Some(VendorIcon::DeepSeek);
    }
    if m.contains("grok") {
        return Some(VendorIcon::Grok);
    }
    if m.contains("gpt") || m.contains("codex") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") || m.contains("/o1") || m.contains("/o3") || m.contains("/o4") {
        return Some(VendorIcon::OpenAI);
    }
    if m.contains("qwen") || m.contains("qwq") {
        return Some(VendorIcon::Qwen);
    }
    if m.contains("kimi") || m.contains("moonshot") {
        return Some(VendorIcon::Kimi);
    }
    if m.contains("minimax") {
        return Some(VendorIcon::Minimax);
    }
    if m.contains("glm") || m.contains("chatglm") || m.contains("zhipu") {
        return Some(VendorIcon::Zhipu);
    }
    if m.contains("mimo") {
        return Some(VendorIcon::Mimo);
    }
    if m.contains("swe-") || m.contains("devin") {
        return Some(VendorIcon::Devin);
    }

    // Fallback to provider hint.
    if p.contains("anthropic") {
        Some(VendorIcon::Anthropic)
    } else if p.contains("google") {
        Some(VendorIcon::Google)
    } else if p.contains("vertex") {
        Some(VendorIcon::Vertex)
    } else if p.contains("openai") {
        Some(VendorIcon::OpenAI)
    } else if p.contains("codex") {
        Some(VendorIcon::Codex)
    } else if p.contains("deepseek") {
        Some(VendorIcon::DeepSeek)
    } else if p.contains("xai") {
        Some(VendorIcon::Xai)
    } else if p.contains("openrouter") {
        Some(VendorIcon::OpenRouter)
    } else if p.contains("alibaba") || p.contains("dashscope") {
        Some(VendorIcon::Alibaba)
    } else if p.contains("zai") {
        Some(VendorIcon::Zai)
    } else if p.contains("zhipu") {
        Some(VendorIcon::Zhipu)
    } else if p.contains("moonshot") {
        Some(VendorIcon::Moonshot)
    } else if p.contains("azure") {
        Some(VendorIcon::Azure)
    } else if p.contains("bedrock") {
        Some(VendorIcon::Bedrock)
    } else if p.contains("devin") {
        Some(VendorIcon::Devin)
    } else if p.contains("ollama") {
        Some(VendorIcon::Ollama)
    } else if p.contains("lmstudio") {
        Some(VendorIcon::LmStudio)
    } else if p.contains("copilot") {
        Some(VendorIcon::Copilot)
    } else if p.contains("kiro") {
        Some(VendorIcon::Kiro)
    } else {
        None
    }
}

/// Renders a crisp, compact 14–16px vendor mark; falls back to a tiny rounded initial dot.
pub fn render_vendor_icon(
    ui: &mut Ui<'_>,
    icon: Option<VendorIcon>,
    fallback_label: &str,
    size: f32,
    mono_tint: Color,
    fallback_bg: Color,
    fallback_fg: Color,
) {
    if let Some(ic) = icon {
        if let Some(bmp) = ic.bitmap(mono_tint) {
            ui.row()
                .style(Style::row().size(size, size).items_center().justify_center())
                .children(|ui| {
                    ui.image(&bmp).size(size, size);
                });
            return;
        }
    }
    let ch = fallback_label
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_string());
    ui.row()
        .style(
            Style::row()
                .size(size, size)
                .items_center()
                .justify_center()
                .rounded(4.0)
                .bg(fallback_bg),
        )
        .children(|ui| {
            ui.text(ch)
                .text_size((size * 0.62).max(8.0))
                .font_semibold()
                .text_color(fallback_fg);
        });
}

/// Minimal inline fallback badge dot used only if needed.
#[allow(dead_code)]
pub fn tiny_swatch(ui: &mut Ui<'_>, size: f32, color: Color) {
    ui.canvas(size, size).pointer_events_none().paint(|pt| {
        pt.rounded(Rect::new(0.0, 0.0, size, size), 2.0, color);
    });
}
