//! 内置厂商价格目录、官方 API 自动计费与实时余额聚合（`.37`）。
//! 预算能力不再新增/展示；本模块仅提供同步展示所需的只读/估算数据。

use crate::{
    Result,
    files::{atomic, now},
};
use ccb_domain::layout::Layout;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 内置价格表版本：内嵌基线价目（离线可用）；联网刷新结果单独缓存在 pricing-cache.json。
pub const PRICING_VERSION: &str = "builtin-2026-12";

/// 单个模型的内置参考价：单位是「货币微单位 / 每百万 token」（1 货币单位 = 1_000_000 微单位）。
/// 例如 2.00 元/百万 token 记为 `2_000_000`，全程用整数折算费用，避免浮点累计误差。
pub struct PricingModel {
    pub model: &'static str,
    pub input_micros: u64,
    pub output_micros: u64,
    pub cache_read_micros: u64,
    pub cache_write_micros: u64,
    pub reasoning_micros: u64,
    pub note: &'static str,
}

pub struct VendorPricing {
    pub vendor: &'static str,
    pub vendor_label: &'static str,
    pub official_hosts: &'static [&'static str],
    pub currency: &'static str,
    /// 官方公开价目页 / 官方文档来源 URL。
    pub source_url: &'static str,
    /// 基线价目记录时间（yyyy-mm）。
    pub updated: &'static str,
    /// 是否已与官方公开价目核对；未核实（false）的价格仅作参考，以厂商账单为准。
    pub verified: bool,
    pub models: &'static [PricingModel],
}

const CNY: &str = "CNY";
const USD: &str = "USD";

/// 内置厂商价格目录（14 家厂商：11 家基线 + 硅基流动 / 讯飞星火 / 零一万物）。
/// 基线价格离线可用；`verified = false` 表示内置参考价（未逐项与官方页面核对），
/// 实际以厂商账单为准；联网刷新见 [`PRICING_SOURCES`] 与 pricing-cache.json。
pub const PRICING_TABLE: &[VendorPricing] = &[
    VendorPricing {
        vendor: "deepseek",
        vendor_label: "DeepSeek",
        official_hosts: &["api.deepseek.com"],
        currency: CNY,
        source_url: "https://api-docs.deepseek.com/zh-cn/quick_start/pricing",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "deepseek-chat",
                input_micros: 2_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 500_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "通用对话；缓存命中按 cache_read 计费",
            },
            PricingModel {
                model: "deepseek-reasoner",
                input_micros: 4_000_000,
                output_micros: 16_000_000,
                cache_read_micros: 1_000_000,
                cache_write_micros: 0,
                reasoning_micros: 16_000_000,
                note: "推理模型；思维链 token 按输出价计费",
            },
            PricingModel {
                model: "deepseek-vl",
                input_micros: 2_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 500_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "多模态对话参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "openai",
        vendor_label: "OpenAI",
        official_hosts: &["api.openai.com"],
        currency: USD,
        source_url: "https://openai.com/api/pricing/",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "gpt-5.4",
                input_micros: 1_250_000,
                output_micros: 10_000_000,
                cache_read_micros: 125_000,
                cache_write_micros: 0,
                reasoning_micros: 10_000_000,
                note: "旗舰通用模型参考价",
            },
            PricingModel {
                model: "gpt-5.4-mini",
                input_micros: 250_000,
                output_micros: 2_000_000,
                cache_read_micros: 25_000,
                cache_write_micros: 0,
                reasoning_micros: 2_000_000,
                note: "轻量通用模型参考价",
            },
            PricingModel {
                model: "gpt-4o",
                input_micros: 2_500_000,
                output_micros: 10_000_000,
                cache_read_micros: 1_250_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "上一代多模态模型参考价",
            },
            PricingModel {
                model: "gpt-4o-mini",
                input_micros: 150_000,
                output_micros: 600_000,
                cache_read_micros: 75_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "低成本多模态模型参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "anthropic",
        vendor_label: "Anthropic",
        official_hosts: &["api.anthropic.com"],
        currency: USD,
        source_url: "https://www.anthropic.com/pricing",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "claude-opus-4-6",
                input_micros: 5_000_000,
                output_micros: 25_000_000,
                cache_read_micros: 500_000,
                cache_write_micros: 6_250_000,
                reasoning_micros: 25_000_000,
                note: "旗舰模型参考价；缓存写入为输入价的 1.25 倍",
            },
            PricingModel {
                model: "claude-sonnet-4-6",
                input_micros: 3_000_000,
                output_micros: 15_000_000,
                cache_read_micros: 300_000,
                cache_write_micros: 3_750_000,
                reasoning_micros: 15_000_000,
                note: "均衡模型参考价",
            },
            PricingModel {
                model: "claude-haiku-4-5",
                input_micros: 1_000_000,
                output_micros: 5_000_000,
                cache_read_micros: 100_000,
                cache_write_micros: 1_250_000,
                reasoning_micros: 5_000_000,
                note: "轻量模型参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "google",
        vendor_label: "Google Gemini",
        official_hosts: &["generativelanguage.googleapis.com"],
        currency: USD,
        source_url: "https://ai.google.dev/gemini-api/docs/pricing",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "gemini-2.5-pro",
                input_micros: 1_250_000,
                output_micros: 10_000_000,
                cache_read_micros: 310_000,
                cache_write_micros: 0,
                reasoning_micros: 10_000_000,
                note: "旗舰多模态推理参考价",
            },
            PricingModel {
                model: "gemini-2.5-flash",
                input_micros: 300_000,
                output_micros: 2_500_000,
                cache_read_micros: 75_000,
                cache_write_micros: 0,
                reasoning_micros: 2_500_000,
                note: "快速多模态参考价",
            },
            PricingModel {
                model: "gemini-2.5-flash-lite",
                input_micros: 100_000,
                output_micros: 400_000,
                cache_read_micros: 25_000,
                cache_write_micros: 0,
                reasoning_micros: 400_000,
                note: "极速低成本参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "qwen",
        vendor_label: "阿里通义千问",
        official_hosts: &["dashscope.aliyuncs.com"],
        currency: CNY,
        source_url: "https://help.aliyun.com/zh/model-studio/models",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "qwen-max",
                input_micros: 2_400_000,
                output_micros: 9_600_000,
                cache_read_micros: 480_000,
                cache_write_micros: 0,
                reasoning_micros: 9_600_000,
                note: "旗舰模型参考价",
            },
            PricingModel {
                model: "qwen-plus",
                input_micros: 800_000,
                output_micros: 2_000_000,
                cache_read_micros: 160_000,
                cache_write_micros: 0,
                reasoning_micros: 2_000_000,
                note: "均衡模型参考价",
            },
            PricingModel {
                model: "qwen-turbo",
                input_micros: 300_000,
                output_micros: 600_000,
                cache_read_micros: 60_000,
                cache_write_micros: 0,
                reasoning_micros: 600_000,
                note: "轻量模型参考价",
            },
            PricingModel {
                model: "qwen3-coder-plus",
                input_micros: 4_000_000,
                output_micros: 16_000_000,
                cache_read_micros: 800_000,
                cache_write_micros: 0,
                reasoning_micros: 16_000_000,
                note: "代码模型参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "zhipu",
        vendor_label: "智谱 GLM",
        official_hosts: &["open.bigmodel.cn"],
        currency: CNY,
        source_url: "https://open.bigmodel.cn/pricing",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "glm-4.6",
                input_micros: 4_000_000,
                output_micros: 16_000_000,
                cache_read_micros: 1_000_000,
                cache_write_micros: 0,
                reasoning_micros: 16_000_000,
                note: "旗舰模型参考价",
            },
            PricingModel {
                model: "glm-4.5",
                input_micros: 2_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 500_000,
                cache_write_micros: 0,
                reasoning_micros: 8_000_000,
                note: "通用模型参考价",
            },
            PricingModel {
                model: "glm-4.5-air",
                input_micros: 800_000,
                output_micros: 2_000_000,
                cache_read_micros: 200_000,
                cache_write_micros: 0,
                reasoning_micros: 2_000_000,
                note: "轻量模型参考价",
            },
            PricingModel {
                model: "glm-4.5-flash",
                input_micros: 500_000,
                output_micros: 1_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 1_000_000,
                note: "免费/低价档参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "moonshot",
        vendor_label: "Moonshot Kimi",
        official_hosts: &["api.moonshot.cn"],
        currency: CNY,
        source_url: "https://platform.kimi.com/docs/pricing/chat",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "kimi-k2-turbo-preview",
                input_micros: 4_000_000,
                output_micros: 16_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 16_000_000,
                note: "Kimi K2 高速版参考价",
            },
            PricingModel {
                model: "moonshot-v1-8k",
                input_micros: 12_000_000,
                output_micros: 12_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "8K 上下文参考价",
            },
            PricingModel {
                model: "moonshot-v1-32k",
                input_micros: 24_000_000,
                output_micros: 24_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "32K 上下文参考价",
            },
            PricingModel {
                model: "moonshot-v1-128k",
                input_micros: 60_000_000,
                output_micros: 60_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "128K 上下文参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "minimax",
        vendor_label: "MiniMax",
        official_hosts: &["api.minimax.chat"],
        currency: CNY,
        source_url: "https://platform.minimaxi.com/document/price",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "minimax-m2",
                input_micros: 2_100_000,
                output_micros: 8_400_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 8_400_000,
                note: "推理模型参考价",
            },
            PricingModel {
                model: "minimax-text-01",
                input_micros: 1_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "长文本模型参考价",
            },
            PricingModel {
                model: "abab6.5s-chat",
                input_micros: 1_000_000,
                output_micros: 1_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "通用对话参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "doubao",
        vendor_label: "字节豆包",
        official_hosts: &["ark.cn-beijing.volces.com"],
        currency: CNY,
        source_url: "https://www.volcengine.com/docs/82379/1099320",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "doubao-seed-1-6",
                input_micros: 2_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 400_000,
                cache_write_micros: 0,
                reasoning_micros: 8_000_000,
                note: "Seed 通用模型参考价",
            },
            PricingModel {
                model: "doubao-1-5-pro-32k",
                input_micros: 800_000,
                output_micros: 2_000_000,
                cache_read_micros: 160_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Pro 32K 参考价",
            },
            PricingModel {
                model: "doubao-1-5-lite-32k",
                input_micros: 300_000,
                output_micros: 600_000,
                cache_read_micros: 60_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Lite 32K 参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "qianfan",
        vendor_label: "百度千帆",
        official_hosts: &["qianfan.baidubce.com"],
        currency: CNY,
        source_url: "https://cloud.baidu.com/product/qianfan",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "ernie-4.5-turbo-128k",
                input_micros: 3_000_000,
                output_micros: 9_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "文心 4.5 Turbo 参考价",
            },
            PricingModel {
                model: "ernie-x1-turbo-32k",
                input_micros: 1_000_000,
                output_micros: 4_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 4_000_000,
                note: "深度思考模型参考价",
            },
            PricingModel {
                model: "ernie-4.0-8k",
                input_micros: 800_000,
                output_micros: 2_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "经典模型参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "hunyuan",
        vendor_label: "腾讯混元",
        official_hosts: &["hunyuan.tencentcloudapi.com"],
        currency: CNY,
        source_url: "https://cloud.tencent.com/document/product/1729/97731",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "hunyuan-turbos-latest",
                input_micros: 1_000_000,
                output_micros: 4_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Turbo S 参考价",
            },
            PricingModel {
                model: "hunyuan-t1-latest",
                input_micros: 2_000_000,
                output_micros: 8_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 8_000_000,
                note: "深度思考模型参考价",
            },
            PricingModel {
                model: "hunyuan-large",
                input_micros: 3_000_000,
                output_micros: 9_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "大参数模型参考价",
            },
        ],
    },
    VendorPricing {
        vendor: "siliconflow",
        vendor_label: "硅基流动 SiliconFlow",
        official_hosts: &["api.siliconflow.cn"],
        currency: CNY,
        source_url: "https://www.siliconflow.cn/pricing",
        updated: "2026-12",
        verified: true,
        models: &[
            PricingModel {
                model: "deepseek-ai/DeepSeek-V3.2",
                input_micros: 4_000_000,
                output_micros: 6_000_000,
                cache_read_micros: 400_000,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Pro 档公开价（¥4/百万输入、¥6/百万输出、缓存价 ¥0.4/百万）",
            },
            PricingModel {
                model: "deepseek-ai/DeepSeek-V3.1-Terminus",
                input_micros: 4_000_000,
                output_micros: 12_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Pro 档公开价（¥4/百万输入、¥12/百万输出）",
            },
        ],
    },
    VendorPricing {
        vendor: "spark",
        vendor_label: "讯飞星火",
        official_hosts: &["spark-api-open.xf-yun.com", "spark-api.xf-yun.com"],
        currency: CNY,
        source_url: "https://xinghuo.xfyun.cn/sparkapi",
        updated: "2026-12",
        verified: false,
        models: &[
            PricingModel {
                model: "4.0Ultra",
                input_micros: 800_000,
                output_micros: 800_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "输入输出同价 ¥0.8/百万 tokens（公开价目多源核对，官方页前端渲染，未核实）",
            },
            PricingModel {
                model: "lite",
                input_micros: 0,
                output_micros: 0,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "Spark Lite 免费档（0 元；多源核对，未核实）",
            },
        ],
    },
    VendorPricing {
        vendor: "yi",
        vendor_label: "零一万物 Yi",
        official_hosts: &["api.lingyiwanwu.com"],
        currency: CNY,
        source_url: "https://platform.lingyiwanwu.com/docs",
        updated: "2026-12",
        verified: true,
        models: &[
            PricingModel {
                model: "yi-lightning",
                input_micros: 990_000,
                output_micros: 990_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "¥0.99/百万 tokens（按输入+输出总 token 计费；平台 2026-09-03 起停止自营 API 调用，历史价）",
            },
            PricingModel {
                model: "yi-vision-v2",
                input_micros: 6_000_000,
                output_micros: 6_000_000,
                cache_read_micros: 0,
                cache_write_micros: 0,
                reasoning_micros: 0,
                note: "视觉模型 ¥6/百万 tokens（总 token 计费；平台已停止自营 API 调用，历史价）",
            },
        ],
    },
];

/// 仅支持官方余额查询、未列入内置价格表的官方 host（不作为计费单价来源）。
const BALANCE_ONLY_OFFICIAL_HOSTS: &[&str] = &["openrouter.ai"];

fn micros_number(micros: u64) -> Value {
    serde_json::Number::from_f64(micros as f64 / 1_000_000.0)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn pricing_model_json(
    model: &PricingModel,
    currency: &str,
    verified: bool,
    origin: &str,
    source_url: &str,
    updated: &str,
) -> Value {
    json!({
        "model": model.model,
        "currency": currency,
        "input_per_million": micros_number(model.input_micros),
        "output_per_million": micros_number(model.output_micros),
        "cache_read_per_million": micros_number(model.cache_read_micros),
        "cache_write_per_million": micros_number(model.cache_write_micros),
        "reasoning_per_million": micros_number(model.reasoning_micros),
        "note": model.note,
        "verified": verified,
        "origin": origin,
        "source_url": source_url,
        "updated": updated,
    })
}

/// 内嵌基线价格目录（离线可用；不含联网刷新叠加，叠加见 [`pricing_json_effective`]）。
pub fn pricing_json() -> Value {
    Value::Array(
        PRICING_TABLE
            .iter()
            .map(|vendor| {
                let models: Vec<Value> = vendor
                    .models
                    .iter()
                    .map(|model| {
                        pricing_model_json(
                            model,
                            vendor.currency,
                            vendor.verified,
                            "builtin",
                            vendor.source_url,
                            vendor.updated,
                        )
                    })
                    .collect();
                json!({
                    "vendor": vendor.vendor,
                    "vendor_label": vendor.vendor_label,
                    "official_hosts": vendor.official_hosts,
                    "currency": vendor.currency,
                    "source_url": vendor.source_url,
                    "updated": vendor.updated,
                    "verified": vendor.verified,
                    "origin": "builtin",
                    "models": models,
                })
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// 在线价目慢刷新（公开价目页 → pricing-cache.json，TTL 6 小时；失败保留旧快照）
// ---------------------------------------------------------------------------

pub const PRICING_CACHE_SCHEMA: &str = "ccb-pricing-cache/1";
pub const PRICING_CACHE_FILE: &str = "pricing-cache.json";
/// 在线价目缓存有效期：6 小时（TTL ≥ 6 小时，懒加载/后台刷新不阻塞启动）。
pub const PRICING_REFRESH_TTL_MS: u64 = 6 * 60 * 60 * 1000;
/// 抓取公开价目页超时：6 秒（要求 5–8 秒）。
pub const PRICING_FETCH_TIMEOUT_MS: u32 = 6000;
const PRICING_FETCH_MAX_BYTES: usize = 3 * 1024 * 1024;
const ONLINE_MAX_MODELS_PER_VENDOR: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PricingSourceKind {
    DeepSeekPricingHtml,
    OpenRouterModelsJson,
}

pub struct PricingSource {
    pub id: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub kind: PricingSourceKind,
    /// 官方公开价目页 = true（可叠加用于自动计费）；第三方聚合参考价 = false（只展示）。
    pub official: bool,
}

/// 联网刷新的公开价目源（离线或失败时回退内嵌基线，不伪造成功）。
pub const PRICING_SOURCES: &[PricingSource] = &[
    PricingSource {
        id: "deepseek_official_pricing",
        label: "DeepSeek 官方价目页",
        url: "https://api-docs.deepseek.com/zh-cn/quick_start/pricing",
        kind: PricingSourceKind::DeepSeekPricingHtml,
        official: true,
    },
    PricingSource {
        id: "openrouter_public_models",
        label: "OpenRouter 公开模型价目 API",
        url: "https://openrouter.ai/api/v1/models",
        kind: PricingSourceKind::OpenRouterModelsJson,
        official: false,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnlineQuote {
    pub vendor: String,
    pub model: String,
    pub currency: String,
    pub input_micros: u64,
    pub output_micros: u64,
    pub cache_read_micros: u64,
    pub cache_write_micros: u64,
    pub reasoning_micros: u64,
    pub note: String,
}

static PRICING_REFRESH_ACTIVE: AtomicBool = AtomicBool::new(false);

fn pricing_date_label(now_ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(now_ms.min(i64::MAX as u64) as i64)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".to_string())
}

/// 简易 HTML 单元格文本清洗：去 `<sup>` 脚注、去标签、解常见实体、压缩空白。
fn html_cell_text(raw: &str) -> String {
    let mut stripped = String::new();
    let mut rest = raw;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(start) = lower.find("<sup") else {
            stripped.push_str(rest);
            break;
        };
        stripped.push_str(&rest[..start]);
        let after = &rest[start..];
        match after.to_ascii_lowercase().find("</sup>") {
            Some(end) => rest = &after[end + "</sup>".len()..],
            None => break,
        }
    }
    let mut text = String::new();
    let mut in_tag = false;
    for ch in stripped.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                text.push(' ');
            }
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn html_table_cells(row: &str) -> Vec<String> {
    let lower = row.to_ascii_lowercase();
    let mut cells = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<td") {
        let start = pos + rel;
        let Some(open_end) = lower[start..].find('>') else {
            break;
        };
        let content_start = start + open_end + 1;
        let Some(close_rel) = lower[content_start..].find("</td>") else {
            break;
        };
        let content_end = content_start + close_rel;
        cells.push(html_cell_text(&row[content_start..content_end]));
        pos = content_end + "</td>".len();
    }
    cells
}

/// 解析 "2元" / "0.04元"（每百万 token 人民币价）→ 货币微单位（1 元 = 1_000_000 微单位）。
/// 必须带 `元` 后缀，避免把并发限制等普通数字误当价格（不猜测、不伪造）。
fn parse_cny_per_million_text(text: &str) -> Option<u64> {
    let stripped = text.trim().strip_suffix('元')?;
    let cleaned = stripped.trim();
    if cleaned.is_empty() {
        return None;
    }
    let value = parse_scaled_decimal(cleaned)?;
    if value < 0 {
        return None;
    }
    u64::try_from(value).ok()
}

/// 解析每 token 美元十进制字符串（如 "0.00000025"）→ 每百万 token 的美元微单位。
fn parse_usd_per_token_to_micros(text: &str) -> Option<u64> {
    let s = text.trim();
    if s.is_empty() || s.starts_with('-') {
        return None;
    }
    let (int_part, frac_part) = match s.split_once('.') {
        Some((i, f)) => (i, f),
        None => (s, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    if int_part.len() > 6 || frac_part.len() > 18 {
        return None;
    }
    let whole: u64 = if int_part.is_empty() {
        0
    } else {
        int_part.parse().ok()?
    };
    let frac = frac_part.as_bytes();
    let mut scaled = 0u64;
    for idx in 0..12 {
        let digit = frac.get(idx).map(|b| u64::from(b - b'0')).unwrap_or(0);
        scaled = scaled * 10 + digit;
    }
    if frac.get(12).is_some_and(|b| *b >= b'5') {
        scaled = scaled.saturating_add(1);
    }
    whole.checked_mul(1_000_000_000_000)?.checked_add(scaled)
}

fn openrouter_vendor(prefix: &str) -> Option<&'static str> {
    match prefix {
        "deepseek" => Some("deepseek"),
        "qwen" => Some("qwen"),
        "z-ai" | "zhipu" => Some("zhipu"),
        "moonshotai" | "moonshot" => Some("moonshot"),
        "minimax" => Some("minimax"),
        "tencent" => Some("hunyuan"),
        "baidu" => Some("qianfan"),
        "bytedance" | "bytedance-seed" | "doubao" => Some("doubao"),
        _ => None,
    }
}

/// 解析 OpenRouter 公开模型价目 JSON（USD/百万 token 参考价），映射到内置国产厂商 id。
pub fn parse_openrouter_models(
    body: &[u8],
    updated: &str,
) -> std::result::Result<Vec<OnlineQuote>, String> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| "价目响应不是有效的 JSON".to_string())?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "缺少 data 数组".to_string())?;
    let mut grouped: BTreeMap<&'static str, BTreeMap<String, OnlineQuote>> = BTreeMap::new();
    for item in data {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(id) = obj.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.starts_with('~') {
            continue;
        }
        let Some((prefix, name)) = id.split_once('/') else {
            continue;
        };
        let Some(vendor) = openrouter_vendor(prefix) else {
            continue;
        };
        let model = name.trim().to_string();
        if model.is_empty() {
            continue;
        }
        let Some(pricing) = obj.get("pricing").and_then(Value::as_object) else {
            continue;
        };
        let Some(input) = pricing
            .get("prompt")
            .and_then(Value::as_str)
            .and_then(parse_usd_per_token_to_micros)
        else {
            continue;
        };
        let Some(output) = pricing
            .get("completion")
            .and_then(Value::as_str)
            .and_then(parse_usd_per_token_to_micros)
        else {
            continue;
        };
        let cache_read = pricing
            .get("input_cache_read")
            .and_then(Value::as_str)
            .and_then(parse_usd_per_token_to_micros)
            .unwrap_or(0);
        let cache_write = pricing
            .get("input_cache_write")
            .and_then(Value::as_str)
            .and_then(parse_usd_per_token_to_micros)
            .unwrap_or(0);
        grouped.entry(vendor).or_default().insert(
            model.clone(),
            OnlineQuote {
                vendor: vendor.to_string(),
                model,
                currency: USD.to_string(),
                input_micros: input,
                output_micros: output,
                cache_read_micros: cache_read,
                cache_write_micros: cache_write,
                reasoning_micros: 0,
                note: format!(
                    "OpenRouter 公开价目（USD 转售参考价，非厂商官方直连价；抓取 {updated}）"
                ),
            },
        );
    }
    let mut quotes = Vec::new();
    for models in grouped.into_values() {
        quotes.extend(models.into_values().take(ONLINE_MAX_MODELS_PER_VENDOR));
    }
    if quotes.is_empty() {
        Err("未找到可映射的国产厂商模型价格".to_string())
    } else {
        Ok(quotes)
    }
}

/// 解析 DeepSeek 官方价目页 HTML 表格：模型名行 + 「百万tokens输入（缓存命中/未命中）」「百万tokens输出」
/// 的空闲/高峰时段价格；取高峰时段价（更保守）记入报价，并在 note 注明空闲价。
pub fn parse_deepseek_pricing_html(
    body: &[u8],
    updated: &str,
) -> std::result::Result<Vec<OnlineQuote>, String> {
    let text = String::from_utf8_lossy(body);
    let lower = text.to_ascii_lowercase();
    let mut table: Option<&str> = None;
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<table") {
        let start = pos + rel;
        let Some(end_rel) = lower[start..].find("</table>") else {
            break;
        };
        let end = start + end_rel + "</table>".len();
        let chunk_lower = &lower[start..end];
        if chunk_lower.contains("百万tokens输入") && chunk_lower.contains("百万tokens输出")
        {
            table = Some(&text[start..end]);
            break;
        }
        pos = end;
    }
    let table = table.ok_or_else(|| "未找到包含模型价格的表格".to_string())?;
    let table_lower = table.to_ascii_lowercase();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = table_lower[pos..].find("<tr") {
        let start = pos + rel;
        let Some(open_end) = table_lower[start..].find('>') else {
            break;
        };
        let content_start = start + open_end + 1;
        let Some(close_rel) = table_lower[content_start..].find("</tr>") else {
            break;
        };
        let content_end = content_start + close_rel;
        let cells = html_table_cells(&table[content_start..content_end]);
        if !cells.is_empty() {
            rows.push(cells);
        }
        pos = content_end + "</tr>".len();
    }
    let mut models: Vec<String> = Vec::new();
    let mut header_idx = None;
    for (idx, cells) in rows.iter().enumerate() {
        if cells.first().map(String::as_str) == Some("模型") && cells.len() >= 2 {
            models = cells[1..]
                .iter()
                .map(|cell| cell.trim().to_string())
                .filter(|cell| !cell.is_empty() && cell != "—")
                .collect();
            header_idx = Some(idx);
            break;
        }
    }
    let Some(header_idx) = header_idx else {
        return Err("价目表缺少模型名行".to_string());
    };
    if models.is_empty() {
        return Err("价目表模型名为空".to_string());
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        InputCacheRead,
        Input,
        Output,
    }
    let mut current: Option<Kind> = None;
    let n = models.len();
    let mut peak_input = vec![None::<u64>; n];
    let mut peak_output = vec![None::<u64>; n];
    let mut peak_cache = vec![None::<u64>; n];
    let mut offpeak_input = vec![None::<u64>; n];
    let mut offpeak_output = vec![None::<u64>; n];
    for cells in rows.iter().skip(header_idx + 1) {
        let compact: String = cells
            .iter()
            .flat_map(|cell| cell.chars())
            .filter(|ch| !ch.is_whitespace())
            .collect();
        if compact.contains("百万tokens输入") {
            current = Some(if compact.contains("缓存命中") {
                Kind::InputCacheRead
            } else {
                Kind::Input
            });
        } else if compact.contains("百万tokens输出") {
            current = Some(Kind::Output);
        }
        let Some(kind) = current else {
            continue;
        };
        if cells.len() <= n {
            continue;
        }
        let price_cells = &cells[cells.len() - n..];
        let mut parsed: Vec<u64> = Vec::with_capacity(n);
        let mut ok = true;
        for cell in price_cells {
            match parse_cny_per_million_text(cell) {
                Some(value) => parsed.push(value),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            continue;
        }
        let is_offpeak = compact.contains("空闲时段");
        let is_peak = compact.contains("高峰时段");
        for (idx, value) in parsed.iter().enumerate().take(n) {
            match kind {
                Kind::InputCacheRead => {
                    if peak_cache[idx].is_none() || is_peak {
                        peak_cache[idx] = Some(*value);
                    }
                }
                Kind::Input => {
                    if is_offpeak && offpeak_input[idx].is_none() {
                        offpeak_input[idx] = Some(*value);
                    } else if peak_input[idx].is_none() || is_peak || !is_offpeak {
                        peak_input[idx] = Some(*value);
                    }
                }
                Kind::Output => {
                    if is_offpeak && offpeak_output[idx].is_none() {
                        offpeak_output[idx] = Some(*value);
                    } else if peak_output[idx].is_none() || is_peak || !is_offpeak {
                        peak_output[idx] = Some(*value);
                    }
                }
            }
        }
    }
    let mut quotes = Vec::new();
    for (idx, model) in models.iter().enumerate() {
        let (Some(input), Some(output)) = (peak_input[idx], peak_output[idx]) else {
            continue;
        };
        if input == 0 && output == 0 {
            continue;
        }
        let mut note = format!("DeepSeek 官方价目页高峰时段价（抓取 {updated}）");
        if let (Some(oi), Some(oo)) = (offpeak_input[idx], offpeak_output[idx]) {
            note.push_str(&format!(
                "；空闲时段 输入 {} 元 / 输出 {} 元",
                format_scaled_decimal(oi as i128),
                format_scaled_decimal(oo as i128)
            ));
        }
        if let Some(cache) = peak_cache[idx] {
            note.push_str(&format!(
                "；缓存命中 {} 元/百万 tokens",
                format_scaled_decimal(cache as i128)
            ));
        }
        quotes.push(OnlineQuote {
            vendor: "deepseek".to_string(),
            model: model.clone(),
            currency: CNY.to_string(),
            input_micros: input,
            output_micros: output,
            cache_read_micros: peak_cache[idx].unwrap_or(0),
            cache_write_micros: 0,
            reasoning_micros: 0,
            note,
        });
    }
    if quotes.is_empty() {
        Err("未解析到任何模型价格（页面结构可能已变化）".to_string())
    } else {
        Ok(quotes)
    }
}

fn pricing_cache_path(settings_dir: &Path) -> PathBuf {
    settings_dir.join(PRICING_CACHE_FILE)
}

fn read_pricing_cache_doc(settings_dir: &Path) -> Option<Value> {
    let text = fs::read_to_string(pricing_cache_path(settings_dir)).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    if doc.get("schema").and_then(Value::as_str) != Some(PRICING_CACHE_SCHEMA) {
        return None;
    }
    Some(doc)
}

fn write_pricing_cache_doc(settings_dir: &Path, doc: &Value) -> Result<()> {
    fs::create_dir_all(settings_dir)
        .map_err(|e| format!("无法创建配置目录 {}：{e}", settings_dir.display()))?;
    let bytes = serde_json::to_vec_pretty(doc)?;
    atomic(&pricing_cache_path(settings_dir), &bytes)?;
    Ok(())
}

fn quote_json(quote: &OnlineQuote) -> Value {
    json!({
        "vendor": quote.vendor,
        "model": quote.model,
        "currency": quote.currency,
        "input_micros": quote.input_micros,
        "output_micros": quote.output_micros,
        "cache_read_micros": quote.cache_read_micros,
        "cache_write_micros": quote.cache_write_micros,
        "reasoning_micros": quote.reasoning_micros,
        "note": quote.note,
    })
}

fn parse_quote_json(raw: &Value) -> Option<OnlineQuote> {
    let obj = raw.as_object()?;
    let text = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let number = |key: &str| obj.get(key).and_then(Value::as_u64).unwrap_or(0);
    let vendor = text("vendor");
    let model = text("model");
    if vendor.is_empty()
        || model.is_empty()
        || vendor.chars().count() > 32
        || model.chars().count() > 200
    {
        return None;
    }
    let currency = text("currency");
    if currency.is_empty()
        || currency.chars().count() > 8
        || !currency.chars().all(|ch| ch.is_ascii_alphabetic())
    {
        return None;
    }
    Some(OnlineQuote {
        vendor,
        model,
        currency,
        input_micros: number("input_micros"),
        output_micros: number("output_micros"),
        cache_read_micros: number("cache_read_micros"),
        cache_write_micros: number("cache_write_micros"),
        reasoning_micros: number("reasoning_micros"),
        note: text("note"),
    })
}

fn pricing_http_get(url: &str, timeout_ms: u32) -> std::result::Result<(u16, Vec<u8>), String> {
    let headers = [
        ("User-Agent", "CCB-Local-Archive/0.1"),
        ("Accept", "application/json, text/html;q=0.9"),
    ];
    let mut seen = 0usize;
    let mut exceeded = false;
    let reply =
        ccb_win_platform::http_stream("GET", url, &headers, None, timeout_ms, &mut |chunk| {
            seen = seen.saturating_add(chunk.len());
            if seen > PRICING_FETCH_MAX_BYTES {
                exceeded = true;
                false
            } else {
                true
            }
        })
        .map_err(|err| format!("请求失败：{err}"))?;
    if exceeded || reply.body.len() > PRICING_FETCH_MAX_BYTES {
        return Err("价目响应超过大小上限".to_string());
    }
    Ok((reply.status, reply.body))
}

/// 刷新在线价目缓存：逐个抓取公开价目源，成功解析则写入缓存；失败保留上次成功快照并标 error。
/// 返回与 `billing-overview.pricing_refresh` 同结构的摘要。
pub fn refresh_pricing_with_sources(
    settings_dir: &Path,
    sources: &[PricingSource],
    timeout_ms: u32,
) -> Value {
    let previous = read_pricing_cache_doc(settings_dir);
    let previous_sources = previous
        .as_ref()
        .and_then(|doc| doc.get("sources"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let attempted_ms = now();
    let updated_label = pricing_date_label(attempted_ms);
    let mut new_sources: Vec<Value> = Vec::new();
    let mut any_ok = false;
    let mut errors: Vec<String> = Vec::new();
    for source in sources {
        let prev = previous_sources
            .iter()
            .find(|s| s.get("id").and_then(Value::as_str) == Some(source.id));
        let result: std::result::Result<Vec<OnlineQuote>, String> =
            match pricing_http_get(source.url, timeout_ms) {
                Ok((status, body)) if (200..=299).contains(&status) => match source.kind {
                    PricingSourceKind::DeepSeekPricingHtml => {
                        parse_deepseek_pricing_html(&body, &updated_label)
                    }
                    PricingSourceKind::OpenRouterModelsJson => {
                        parse_openrouter_models(&body, &updated_label)
                    }
                },
                Ok((status, _)) => Err(format!("HTTP {status}")),
                Err(err) => Err(err),
            };
        match result {
            Ok(quotes) => {
                any_ok = true;
                new_sources.push(json!({
                    "id": source.id,
                    "label": source.label,
                    "url": source.url,
                    "official": source.official,
                    "status": "ok",
                    "detail": format!("已解析 {} 条模型价格", quotes.len()),
                    "fetched_ms": attempted_ms,
                    "attempt_ms": attempted_ms,
                    "updated": updated_label,
                    "quotes": quotes.iter().map(quote_json).collect::<Vec<_>>(),
                }));
            }
            Err(err) => {
                errors.push(format!("{}：{err}", source.label));
                let prev_quotes = prev
                    .and_then(|p| p.get("quotes"))
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                let prev_fetched = prev
                    .and_then(|p| p.get("fetched_ms"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let prev_updated = prev
                    .and_then(|p| p.get("updated"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                new_sources.push(json!({
                    "id": source.id,
                    "label": source.label,
                    "url": source.url,
                    "official": source.official,
                    "status": "error",
                    "detail": err,
                    "fetched_ms": prev_fetched,
                    "attempt_ms": attempted_ms,
                    "updated": prev_updated,
                    "quotes": prev_quotes,
                }));
            }
        }
    }
    let all_ok = any_ok && errors.is_empty();
    let previous_checked = previous
        .as_ref()
        .and_then(|doc| doc.get("checked_ms"))
        .and_then(Value::as_u64);
    let previous_expires = previous
        .as_ref()
        .and_then(|doc| doc.get("expires_ms"))
        .and_then(Value::as_u64);
    let (checked_ms, expires_ms) = if any_ok {
        (
            json!(attempted_ms),
            json!(attempted_ms.saturating_add(PRICING_REFRESH_TTL_MS)),
        )
    } else {
        (json!(previous_checked), json!(previous_expires))
    };
    let detail = if all_ok {
        format!(
            "在线价目已刷新：{} 个来源，缓存 {} 小时",
            new_sources.len(),
            PRICING_REFRESH_TTL_MS / 3_600_000
        )
    } else if any_ok {
        format!("部分来源刷新失败（已保留其旧快照）：{}", errors.join("；"))
    } else {
        format!(
            "在线价目刷新失败（保留缓存/回退内嵌基线，不伪造成功）：{}",
            errors.join("；")
        )
    };
    let doc = json!({
        "schema": PRICING_CACHE_SCHEMA,
        "attempt_ms": attempted_ms,
        "checked_ms": checked_ms,
        "expires_ms": expires_ms,
        "status": if all_ok { "ok" } else { "error" },
        "detail": detail,
        "sources": new_sources,
    });
    let _ = write_pricing_cache_doc(settings_dir, &doc);
    pricing_refresh_info_at(settings_dir, now())
}

/// 在线价目刷新状态摘要（供 `billing-overview.pricing_refresh` 输出；不触发网络）。
pub fn pricing_refresh_info_at(settings_dir: &Path, now_ms: u64) -> Value {
    let Some(doc) = read_pricing_cache_doc(settings_dir) else {
        return json!({
            "status": "idle",
            "status_label": "未刷新（使用内嵌基线价目）",
            "stale": true,
            "cached": false,
            "ttl_ms": PRICING_REFRESH_TTL_MS,
            "timeout_ms": PRICING_FETCH_TIMEOUT_MS,
            "checked_ms": Value::Null,
            "expires_ms": Value::Null,
            "attempt_ms": Value::Null,
            "age_ms": Value::Null,
            "detail": "尚未联网刷新在线价目；当前展示内嵌基线价目（离线可用）。",
            "sources": [],
            "source_urls": PRICING_SOURCES.iter().map(|s| s.url).collect::<Vec<_>>(),
        });
    };
    let attempt_status = doc.get("status").and_then(Value::as_str).unwrap_or("error");
    let checked_ms = doc.get("checked_ms").and_then(Value::as_u64);
    let expires_ms = doc.get("expires_ms").and_then(Value::as_u64);
    let attempt_ms = doc.get("attempt_ms").and_then(Value::as_u64);
    let sources: Vec<Value> = doc
        .get("sources")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|source| {
                    let models_count = source
                        .get("quotes")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0);
                    json!({
                        "id": source.get("id").cloned().unwrap_or(Value::Null),
                        "label": source.get("label").cloned().unwrap_or(Value::Null),
                        "url": source.get("url").cloned().unwrap_or(Value::Null),
                        "official": source.get("official").cloned().unwrap_or(json!(false)),
                        "status": source.get("status").cloned().unwrap_or(json!("error")),
                        "detail": source.get("detail").cloned().unwrap_or(json!("")),
                        "fetched_ms": source.get("fetched_ms").cloned().unwrap_or(Value::Null),
                        "attempt_ms": source.get("attempt_ms").cloned().unwrap_or(Value::Null),
                        "updated": source.get("updated").cloned().unwrap_or(json!("")),
                        "models": models_count,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let cached = sources
        .iter()
        .any(|source| source.get("models").and_then(Value::as_u64).unwrap_or(0) > 0);
    let expired = expires_ms.is_some_and(|at| at <= now_ms);
    let status = if attempt_status == "error" {
        "error"
    } else if checked_ms.is_none() || expires_ms.is_none() || expired {
        "stale"
    } else {
        "ok"
    };
    let stale = status != "ok";
    let mut detail = doc
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if status == "stale" {
        detail.push_str("（缓存已过期，仍展示上次成功快照；内嵌基线兜底）");
    }
    if status == "error" && cached {
        detail.push_str("（保留上次成功快照，不伪造成功）");
    }
    let status_label = match status {
        "ok" => "在线价目已刷新",
        "error" => "在线价目刷新失败（保留缓存）",
        "stale" => "在线价目缓存已过期",
        _ => "未刷新",
    };
    json!({
        "status": status,
        "status_label": status_label,
        "stale": stale,
        "cached": cached,
        "ttl_ms": PRICING_REFRESH_TTL_MS,
        "timeout_ms": PRICING_FETCH_TIMEOUT_MS,
        "checked_ms": checked_ms,
        "expires_ms": expires_ms,
        "attempt_ms": attempt_ms,
        "age_ms": checked_ms.map(|at| now_ms.saturating_sub(at)),
        "detail": detail,
        "sources": sources,
        "source_urls": PRICING_SOURCES.iter().map(|s| s.url).collect::<Vec<_>>(),
    })
}

pub fn pricing_refresh_info(settings_dir: &Path) -> Value {
    pricing_refresh_info_at(settings_dir, now())
}

/// 懒加载/后台刷新：缓存缺失或非 ok（过期/失败/未刷新）时启动后台线程刷新，立即返回是否启动。
/// 主流程（`billing-overview` 默认调用）不阻塞；测试/离线环境不触发网络。
pub fn maybe_spawn_pricing_refresh(layout: Layout) -> bool {
    let settings_dir = layout.settings_dir();
    let info = pricing_refresh_info_at(&settings_dir, now());
    if info.get("status").and_then(Value::as_str) == Some("ok") {
        return false;
    }
    if PRICING_REFRESH_ACTIVE.swap(true, Ordering::SeqCst) {
        return false;
    }
    std::thread::spawn(move || {
        let _ = refresh_pricing_with_sources(
            &layout.settings_dir(),
            PRICING_SOURCES,
            PRICING_FETCH_TIMEOUT_MS,
        );
        PRICING_REFRESH_ACTIVE.store(false, Ordering::SeqCst);
    });
    true
}

/// 有效价目：内嵌基线 + 在线缓存快照（在线模型标 origin=online；official 来源才标 verified）。
pub fn pricing_json_effective(settings_dir: &Path) -> Value {
    let mut vendors = pricing_json();
    let Some(doc) = read_pricing_cache_doc(settings_dir) else {
        return vendors;
    };
    let Some(sources) = doc.get("sources").and_then(Value::as_array) else {
        return vendors;
    };
    let Some(vendor_arr) = vendors.as_array_mut() else {
        return vendors;
    };
    for source in sources {
        let official = source
            .get("official")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let source_url = source.get("url").and_then(Value::as_str).unwrap_or("");
        let updated = source.get("updated").and_then(Value::as_str).unwrap_or("");
        let fetched_ms = source.get("fetched_ms").cloned().unwrap_or(Value::Null);
        let quotes = source
            .get("quotes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for raw in quotes {
            let Some(quote) = parse_quote_json(&raw) else {
                continue;
            };
            let Some(vendor) = vendor_arr.iter_mut().find(|vendor| {
                vendor.get("vendor").and_then(Value::as_str) == Some(quote.vendor.as_str())
            }) else {
                continue;
            };
            let Some(models) = vendor.get_mut("models").and_then(Value::as_array_mut) else {
                continue;
            };
            let exists = models.iter().any(|model| {
                model.get("model").and_then(Value::as_str) == Some(quote.model.as_str())
                    && model.get("currency").and_then(Value::as_str)
                        == Some(quote.currency.as_str())
                    && model.get("origin").and_then(Value::as_str) == Some("online")
            });
            if exists {
                continue;
            }
            models.push(json!({
                "model": quote.model,
                "currency": quote.currency,
                "input_per_million": micros_number(quote.input_micros),
                "output_per_million": micros_number(quote.output_micros),
                "cache_read_per_million": micros_number(quote.cache_read_micros),
                "cache_write_per_million": micros_number(quote.cache_write_micros),
                "reasoning_per_million": micros_number(quote.reasoning_micros),
                "note": quote.note,
                "verified": official,
                "origin": "online",
                "source_url": source_url,
                "updated": updated,
                "fetched_ms": fetched_ms,
            }));
        }
    }
    vendors
}

/// 在线官方来源快照中匹配 (vendor, model) 的报价（用于自动计费叠加）。
fn official_online_quote(settings_dir: &Path, vendor: &str, model: &str) -> Option<OnlineQuote> {
    let doc = read_pricing_cache_doc(settings_dir)?;
    let model_trim = model.trim();
    let sources = doc.get("sources")?.as_array()?;
    for source in sources {
        if source.get("official").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let quotes = source.get("quotes").and_then(Value::as_array)?;
        for raw in quotes {
            let Some(quote) = parse_quote_json(raw) else {
                continue;
            };
            if quote.vendor.eq_ignore_ascii_case(vendor)
                && quote.model.eq_ignore_ascii_case(model_trim)
            {
                return Some(quote);
            }
        }
    }
    None
}

/// 有效单价（输入/输出微单位、币种、来源 builtin/online）：官方在线快照优先，其次内嵌基线。
pub fn pricing_lookup(
    settings_dir: &Path,
    vendor: &str,
    model: &str,
) -> Option<(u64, u64, String, &'static str)> {
    if let Some(quote) = official_online_quote(settings_dir, vendor, model) {
        return Some((
            quote.input_micros,
            quote.output_micros,
            quote.currency,
            "online",
        ));
    }
    let entry = pricing_model(vendor, model)?;
    let currency = PRICING_TABLE
        .iter()
        .find(|v| v.vendor == vendor)
        .map(|v| v.currency.to_string())
        .unwrap_or_else(|| CNY.to_string());
    Some((entry.input_micros, entry.output_micros, currency, "builtin"))
}

/// 提取 http(s) URL 的小写 host（去端口、去 userinfo、去尾部点）；解析失败返回 None。
pub fn url_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return None;
    }
    let host_port = match authority.rsplit_once('@') {
        Some((_, h)) => h,
        None => authority,
    };
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        inner.split_once(']').map(|(h, _)| h.to_string())?
    } else {
        match host_port.rsplit_once(':') {
            Some((h, _)) => h.to_string(),
            None => host_port.to_string(),
        }
    };
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() { None } else { Some(host) }
}

/// 只按官方 host 白名单识别价格表厂商；不解析、不探测任何自定义中转地址。
pub fn identify_vendor_by_host(host: &str) -> Option<&'static VendorPricing> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    PRICING_TABLE
        .iter()
        .find(|vendor| vendor.official_hosts.iter().any(|h| *h == host))
}

pub fn identify_vendor_by_base_url(base_url: &str) -> Option<&'static VendorPricing> {
    let host = url_host(base_url)?;
    identify_vendor_by_host(&host)
}

/// 是否官方直连地址（价格表厂商或仅余额查询的官方 host）。
pub fn is_official_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    identify_vendor_by_host(&host).is_some()
        || BALANCE_ONLY_OFFICIAL_HOSTS.iter().any(|h| *h == host)
}

pub fn is_official_base_url(base_url: &str) -> bool {
    url_host(base_url).is_some_and(|host| is_official_host(&host))
}

/// 在价格表中查找指定厂商的模型（模型名大小写不敏感）。
pub fn pricing_model(vendor: &str, model: &str) -> Option<&'static PricingModel> {
    let vendor = PRICING_TABLE.iter().find(|v| v.vendor == vendor)?;
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    vendor
        .models
        .iter()
        .find(|entry| entry.model.eq_ignore_ascii_case(model))
}

/// 按接口地址与模型名匹配价格条目；非官方 host 或未知模型返回 None（不伪造价格）。
pub fn pricing_match(
    base_url: &str,
    model: &str,
) -> Option<(&'static VendorPricing, &'static PricingModel)> {
    let vendor = identify_vendor_by_base_url(base_url)?;
    let entry = pricing_model(vendor.vendor, model)?;
    Some((vendor, entry))
}

// ---------------------------------------------------------------------------
// 十进制字符串精确运算（聚合与费用估算共用）
// ---------------------------------------------------------------------------

const DECIMAL_SCALE: i128 = 1_000_000;

fn parse_scaled_decimal(text: &str) -> Option<i128> {
    let s = text.trim();
    if s.is_empty() {
        return None;
    }
    let (negative, unsigned) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => (i, f),
        None => (unsigned, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    // 限制输入长度，避免 i128 溢出；余额/费用远小于该范围。
    if int_part.len() > 18 || frac_part.len() > 12 {
        return None;
    }
    let int_value: i128 = if int_part.is_empty() {
        0
    } else {
        int_part.parse().ok()?
    };
    let frac = frac_part.as_bytes();
    let mut scaled = 0i128;
    for idx in 0..6 {
        let digit = frac.get(idx).map(|b| i128::from(b - b'0')).unwrap_or(0);
        scaled = scaled * 10 + digit;
    }
    // 第 7 位起四舍五入到 6 位小数。
    if frac.get(6).is_some_and(|b| *b >= b'5') {
        scaled += 1;
    }
    let mut value = int_value * DECIMAL_SCALE + scaled;
    if negative {
        value = -value;
    }
    Some(value)
}

fn format_scaled_decimal(value: i128) -> String {
    let negative = value < 0;
    let abs = value.unsigned_abs();
    let int_part = abs / (DECIMAL_SCALE as u128);
    let frac_part = abs % (DECIMAL_SCALE as u128);
    let mut frac_text = format!("{frac_part:06}");
    while frac_text.len() > 2 && frac_text.ends_with('0') {
        frac_text.pop();
    }
    let sign = if negative { "-" } else { "" };
    format!("{sign}{int_part}.{frac_text}")
}

/// 十进制字符串相加（6 位小数精度，四舍五入），避免浮点误差；非法输入返回 None。
pub fn add_decimal(a: &str, b: &str) -> Option<String> {
    let x = parse_scaled_decimal(a)?;
    let y = parse_scaled_decimal(b)?;
    Some(format_scaled_decimal(x.checked_add(y)?))
}

/// 十进制字符串相减；结果为负时保留负号（用于 OpenRouter 额度与已用比较）。
pub fn sub_decimal(a: &str, b: &str) -> Option<String> {
    let x = parse_scaled_decimal(a)?;
    let y = parse_scaled_decimal(b)?;
    Some(format_scaled_decimal(x.checked_sub(y)?))
}

/// 归一化十进制字符串（至少 2 位小数、最多 6 位小数）。
pub fn normalize_decimal(a: &str) -> Option<String> {
    Some(format_scaled_decimal(parse_scaled_decimal(a)?))
}

// ---------------------------------------------------------------------------
// 官方 API 自动计费台账（layout.settings_dir()/auto-billing.json）
// ---------------------------------------------------------------------------

pub const AUTO_BILLING_SCHEMA: &str = "ccb-auto-billing/1";
pub const AUTO_BILLING_FILE: &str = "auto-billing.json";
pub const AUTO_BILLING_MAX_ENTRIES: usize = 20;
const AUTO_BILLING_MAX_TEXT: usize = 200;

fn auto_billing_path(layout: &Layout) -> PathBuf {
    layout.settings_dir().join(AUTO_BILLING_FILE)
}

fn auto_billing_for_settings_dir(settings_dir: &Path) -> PathBuf {
    settings_dir.join(AUTO_BILLING_FILE)
}

fn truncate_text(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn empty_ledger() -> Value {
    json!({
        "observed_requests": 0u64,
        "prompt_tokens": 0u64,
        "completion_tokens": 0u64,
        "total_tokens": 0u64,
        "costs": {"CNY": 0u64, "USD": 0u64},
        "unknown_requests": 0u64,
        "last_ms": Value::Null,
        "entries": [],
    })
}

fn sanitize_ledger_entry(entry: &Value) -> Option<Value> {
    let obj = entry.as_object()?;
    let text = |key: &str| -> String {
        obj.get(key)
            .and_then(Value::as_str)
            .map(|s| truncate_text(s, AUTO_BILLING_MAX_TEXT))
            .unwrap_or_default()
    };
    let number = |key: &str| obj.get(key).and_then(Value::as_u64).unwrap_or(0);
    Some(json!({
        "time": number("time"),
        "interface_id": text("interface_id"),
        "alias": text("alias"),
        "vendor": text("vendor"),
        "model": text("model"),
        "prompt_tokens": number("prompt_tokens"),
        "completion_tokens": number("completion_tokens"),
        "cost_micros": number("cost_micros"),
        "currency": text("currency"),
        "price_source": text("price_source"),
        "matched": obj.get("matched").and_then(Value::as_bool).unwrap_or(false),
    }))
}

fn load_ledger_from(path: &Path) -> Value {
    let Ok(text) = fs::read_to_string(path) else {
        return empty_ledger();
    };
    let Ok(raw) = serde_json::from_str::<Value>(&text) else {
        return empty_ledger();
    };
    if raw.get("schema").and_then(Value::as_str) != Some(AUTO_BILLING_SCHEMA) {
        return empty_ledger();
    }
    let number = |key: &str| raw.get(key).and_then(Value::as_u64).unwrap_or(0);
    let mut costs = Map::new();
    costs.insert("CNY".to_string(), json!(0u64));
    costs.insert("USD".to_string(), json!(0u64));
    if let Some(map) = raw.get("costs").and_then(Value::as_object) {
        for (key, value) in map {
            if !key.is_empty()
                && key.chars().count() <= 8
                && key.chars().all(|ch| ch.is_ascii_alphabetic())
            {
                costs.insert(key.clone(), json!(value.as_u64().unwrap_or(0)));
            }
        }
    }
    let entries: Vec<Value> = raw
        .get("entries")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(sanitize_ledger_entry)
                .take(AUTO_BILLING_MAX_ENTRIES)
                .collect()
        })
        .unwrap_or_default();
    json!({
        "observed_requests": number("observed_requests"),
        "prompt_tokens": number("prompt_tokens"),
        "completion_tokens": number("completion_tokens"),
        "total_tokens": number("total_tokens"),
        "costs": Value::Object(costs),
        "unknown_requests": number("unknown_requests"),
        "last_ms": raw.get("last_ms").filter(|v| v.is_u64()).cloned().unwrap_or(Value::Null),
        "entries": entries,
    })
}

fn write_ledger_to(path: &Path, doc: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("无法创建配置目录 {}：{e}", dir.display()))?;
    }
    let number = |key: &str| doc.get(key).and_then(Value::as_u64).unwrap_or(0);
    let entries: Vec<Value> = doc
        .get("entries")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(sanitize_ledger_entry)
                .take(AUTO_BILLING_MAX_ENTRIES)
                .collect()
        })
        .unwrap_or_default();
    let payload = json!({
        "schema": AUTO_BILLING_SCHEMA,
        "observed_requests": number("observed_requests"),
        "prompt_tokens": number("prompt_tokens"),
        "completion_tokens": number("completion_tokens"),
        "total_tokens": number("total_tokens"),
        "costs": doc.get("costs").cloned().unwrap_or_else(|| json!({"CNY": 0u64, "USD": 0u64})),
        "unknown_requests": number("unknown_requests"),
        "last_ms": doc.get("last_ms").cloned().unwrap_or(Value::Null),
        "entries": entries,
    });
    let bytes = serde_json::to_vec_pretty(&payload)?;
    atomic(path, &bytes)?;
    Ok(())
}

/// 读取自动计费台账（缺失或损坏时返回零值结构，不报错、不伪造数据）。
pub fn auto_billing_overview(layout: &Layout) -> Value {
    load_ledger_from(&auto_billing_path(layout))
}

/// 从 usage 提取 prompt/completion token 数；兼容 OpenAI/Anthropic/Gemini 字段名。
/// 只有 total_tokens、没有输入/输出拆分时返回 None（不猜测、不记 0 元请求）。
pub fn usage_tokens(usage: &Value) -> Option<(u64, u64)> {
    let obj = usage.as_object()?;
    let pick = |keys: &[&str]| -> Option<u64> {
        keys.iter()
            .find_map(|key| obj.get(*key).and_then(Value::as_u64))
    };
    let prompt = pick(&["prompt_tokens", "input_tokens", "promptTokenCount"]).unwrap_or(0);
    let completion =
        pick(&["completion_tokens", "output_tokens", "candidatesTokenCount"]).unwrap_or(0);
    if prompt == 0 && completion == 0 {
        return None;
    }
    Some((prompt, completion))
}

/// 费用折算：整数 micros（1e-6 货币单位），四舍五入到 1e-6，避免浮点累计误差。
/// 说明：缓存读写与推理 token 通常已包含在输入/输出计数中，费用只按输入/输出单价折算，
/// 其余单价仅作参考展示，避免重复计费。
pub fn compute_cost_micros_raw(
    prompt_tokens: u64,
    completion_tokens: u64,
    input_micros: u64,
    output_micros: u64,
) -> u64 {
    let total = u128::from(prompt_tokens) * u128::from(input_micros)
        + u128::from(completion_tokens) * u128::from(output_micros);
    let rounded = (total + 500_000) / 1_000_000;
    u64::try_from(rounded).unwrap_or(u64::MAX)
}

pub fn compute_cost_micros(
    prompt_tokens: u64,
    completion_tokens: u64,
    model: &PricingModel,
) -> u64 {
    compute_cost_micros_raw(
        prompt_tokens,
        completion_tokens,
        model.input_micros,
        model.output_micros,
    )
}

/// 记录一次真实拿到 usage 的官方接口调用。
/// - 非官方 host：直接忽略（返回 None，不写盘）；
/// - 官方 host 但模型不在价格表：计入观察次数与 unknown_requests，cost_micros=0，不伪造费用；
/// - 只写入脱敏字段（无 Key、无提示词、无响应正文）。
pub fn record_usage(
    layout: &Layout,
    base_url: &str,
    interface_id: &str,
    alias: &str,
    model: &str,
    usage: &Value,
) -> Result<Option<Value>> {
    record_usage_in(
        &layout.settings_dir(),
        base_url,
        interface_id,
        alias,
        model,
        usage,
    )
}

/// 与 [`record_usage`] 相同，但直接指定 settings 目录（供测试与模块内复用）。
pub fn record_usage_in(
    settings_dir: &Path,
    base_url: &str,
    interface_id: &str,
    alias: &str,
    model: &str,
    usage: &Value,
) -> Result<Option<Value>> {
    let Some((prompt_tokens, completion_tokens)) = usage_tokens(usage) else {
        return Ok(None);
    };
    let Some(vendor) = identify_vendor_by_base_url(base_url) else {
        return Ok(None);
    };
    let time = now();
    let (cost_micros, currency, matched, price_source) =
        match pricing_lookup(settings_dir, vendor.vendor, model) {
            Some((input_micros, output_micros, currency, source)) => (
                compute_cost_micros_raw(
                    prompt_tokens,
                    completion_tokens,
                    input_micros,
                    output_micros,
                ),
                currency,
                true,
                source.to_string(),
            ),
            None => (0, vendor.currency.to_string(), false, "none".to_string()),
        };
    let entry = json!({
        "time": time,
        "interface_id": truncate_text(interface_id.trim(), AUTO_BILLING_MAX_TEXT),
        "alias": truncate_text(alias.trim(), AUTO_BILLING_MAX_TEXT),
        "vendor": vendor.vendor,
        "model": truncate_text(model.trim(), AUTO_BILLING_MAX_TEXT),
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "cost_micros": cost_micros,
        "currency": currency,
        "price_source": price_source,
        "matched": matched,
    });
    let path = auto_billing_for_settings_dir(settings_dir);
    let doc = load_ledger_from(&path);
    let observed = doc
        .get("observed_requests")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(1);
    let prompt_total = doc
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(prompt_tokens);
    let completion_total = doc
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(completion_tokens);
    let total_tokens = doc
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(prompt_tokens.saturating_add(completion_tokens));
    let unknown = doc
        .get("unknown_requests")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .saturating_add(u64::from(!matched));
    let mut costs = doc
        .get("costs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    costs
        .entry("CNY".to_string())
        .or_insert_with(|| json!(0u64));
    costs
        .entry("USD".to_string())
        .or_insert_with(|| json!(0u64));
    let previous_cost = costs
        .get(currency.as_str())
        .and_then(Value::as_u64)
        .unwrap_or(0);
    costs.insert(
        currency.clone(),
        json!(previous_cost.saturating_add(cost_micros)),
    );
    let mut entries: Vec<Value> = doc
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    entries.insert(0, entry.clone());
    entries.truncate(AUTO_BILLING_MAX_ENTRIES);
    let next = json!({
        "observed_requests": observed,
        "prompt_tokens": prompt_total,
        "completion_tokens": completion_total,
        "total_tokens": total_tokens,
        "costs": Value::Object(costs),
        "unknown_requests": unknown,
        "last_ms": time,
        "entries": entries,
    });
    write_ledger_to(&path, &next)?;
    Ok(Some(entry))
}

/// 测试辅助：读取指定 settings 目录下的台账（与生产读取逻辑一致）。
#[cfg(test)]
pub fn auto_billing_overview_at(settings_dir: &Path) -> Value {
    load_ledger_from(&auto_billing_for_settings_dir(settings_dir))
}
