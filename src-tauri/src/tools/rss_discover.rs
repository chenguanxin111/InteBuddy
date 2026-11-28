// RSS / Atom 订阅源探测、目录筛选与实测连通性验证
// 工程约束：所有返回给模型或用户的订阅源都必须通过真实拉取与解析校验，严禁返回猜测链接。

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use crate::providers::rss;
use crate::tools::web_fetch::strip_html;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) InteBuddy/0.1 Safari/537.36";

/// 单次探测与验证超时（秒）
const FETCH_TIMEOUT_SECS: u64 = 8;

/// 单响应体读取上限 2MB，防止超大页面或异常流占满内存
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// 常见 RSS / Atom 约定路径，当网页未声明 <link> 或声明均失效时尝试
const COMMON_FEED_PATHS: &[&str] = &[
    "/feed",
    "/rss.xml",
    "/atom.xml",
    "/rss",
    "/feed.xml",
    "/index.xml",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredFeed {
    pub name: String,
    pub url: String,
    pub site_url: String,
    pub tags: Vec<String>,
    pub item_count: usize,
    pub latest_title: String,
    pub latest_published_at: String,
    pub already_subscribed: bool,
    /// 来源标记：direct | sniff | catalog
    pub origin: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoverFeedsResult {
    pub probed_count: usize,
    pub verified_count: usize,
    pub failed_count: usize,
    pub feeds: Vec<DiscoveredFeed>,
}

#[derive(Debug, Clone, Copy)]
pub struct CatalogEntry {
    pub name: &'static str,
    pub site_url: &'static str,
    pub feed_url: &'static str,
    pub tags: &'static [&'static str],
    pub keywords: &'static [&'static str],
}

/// 内置精选且长期活跃的公开 RSS / Atom 订阅源目录（均在返回前实测验证）
const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        name: "少数派",
        site_url: "https://sspai.com",
        feed_url: "https://sspai.com/feed",
        tags: &["数码", "效率", "软件"],
        keywords: &[
            "少数派",
            "sspai",
            "软件",
            "效率",
            "工具",
            "数码",
            "ai工具",
            "苹果",
            "windows",
            "科技",
        ],
    },
    CatalogEntry {
        name: "爱范儿",
        site_url: "https://www.ifanr.com",
        feed_url: "https://www.ifanr.com/feed",
        tags: &["科技", "智能硬件", "消费电子"],
        keywords: &[
            "爱范儿",
            "ifanr",
            "科技",
            "消费电子",
            "硬件",
            "智能硬件",
            "ai",
            "手机",
            "汽车",
            "机器人",
        ],
    },
    CatalogEntry {
        name: "IT之家",
        site_url: "https://www.ithome.com",
        feed_url: "https://www.ithome.com/rss/",
        tags: &["科技快讯", "硬件", "半导体"],
        keywords: &[
            "it之家",
            "ithome",
            "数码",
            "硬件",
            "芯片",
            "半导体",
            "存储",
            "显卡",
            "gpu",
            "手机",
            "ai",
            "科技",
        ],
    },
    CatalogEntry {
        name: "极客公园",
        site_url: "https://www.geekpark.net",
        feed_url: "https://www.geekpark.net/rss",
        tags: &["科技", "AI", "产品"],
        keywords: &[
            "极客公园",
            "geekpark",
            "科技",
            "产品",
            "ai",
            "大模型",
            "机器人",
            "具身智能",
            "商业",
            "创业",
        ],
    },
    CatalogEntry {
        name: "阮一峰的网络日志",
        site_url: "https://www.ruanyifeng.com/blog/",
        feed_url: "https://www.ruanyifeng.com/blog/atom.xml",
        tags: &["工程", "开源", "科技周刊"],
        keywords: &[
            "阮一峰",
            "ruanyifeng",
            "开源",
            "编程",
            "工程",
            "前端",
            "周刊",
            "科技",
            "ai",
            "开发者",
        ],
    },
    CatalogEntry {
        name: "美团技术团队",
        site_url: "https://tech.meituan.com",
        feed_url: "https://tech.meituan.com/feed/",
        tags: &["工程博客", "架构", "算法"],
        keywords: &[
            "美团",
            "meituan",
            "工程",
            "架构",
            "后端",
            "算法",
            "大模型",
            "推荐系统",
            "系统",
            "开源",
        ],
    },
    CatalogEntry {
        name: "InfoQ 中文",
        site_url: "https://www.infoq.cn",
        feed_url: "https://www.infoq.cn/feed",
        tags: &["软件架构", "AI", "工程"],
        keywords: &[
            "infoq",
            "架构",
            "工程",
            "大模型",
            "ai",
            "云原生",
            "开源",
            "研发",
            "编程",
        ],
    },
    CatalogEntry {
        name: "Hugging Face Blog",
        site_url: "https://huggingface.co/blog",
        feed_url: "https://huggingface.co/blog/feed.xml",
        tags: &["AI", "开源模型", "LLM"],
        keywords: &[
            "huggingface",
            "hf",
            "ai",
            "llm",
            "大模型",
            "开源",
            "开源模型",
            "多模态",
            "微调",
            "推理",
            "agent",
        ],
    },
    CatalogEntry {
        name: "OpenAI News",
        site_url: "https://openai.com/news/",
        feed_url: "https://openai.com/news/rss.xml",
        tags: &["AI", "大模型", "一手官方"],
        keywords: &[
            "openai",
            "gpt",
            "chatgpt",
            "ai",
            "llm",
            "大模型",
            "人工智能",
            "agent",
            "推理",
        ],
    },
    CatalogEntry {
        name: "Google DeepMind Blog",
        site_url: "https://deepmind.google/discover/blog/",
        feed_url: "https://deepmind.google/blog/rss.xml",
        tags: &["AI", "前沿科研", "机器人"],
        keywords: &[
            "deepmind",
            "google",
            "gemini",
            "ai",
            "llm",
            "大模型",
            "科研",
            "robotics",
            "机器人",
            "具身智能",
        ],
    },
    CatalogEntry {
        name: "MIT Technology Review",
        site_url: "https://www.technologyreview.com",
        feed_url: "https://www.technologyreview.com/feed/",
        tags: &["前沿科技", "AI", "半导体"],
        keywords: &[
            "mit",
            "technology review",
            "科技",
            "前沿",
            "ai",
            "llm",
            "芯片",
            "semiconductor",
            "机器人",
            "robotics",
            "生物",
        ],
    },
    CatalogEntry {
        name: "IEEE Spectrum Robotics",
        site_url: "https://spectrum.ieee.org/topic/robotics/",
        feed_url: "https://spectrum.ieee.org/feeds/topic/robotics.rss",
        tags: &["机器人", "具身智能", "IEEE"],
        keywords: &[
            "ieee",
            "robotics",
            "robot",
            "机器人",
            "具身智能",
            "人形机器人",
            "自动化",
            "机械臂",
            "控制",
        ],
    },
    CatalogEntry {
        name: "The Robot Report",
        site_url: "https://www.therobotreport.com",
        feed_url: "https://www.therobotreport.com/feed/",
        tags: &["机器人", "具身智能", "产业"],
        keywords: &[
            "robot",
            "robotics",
            "机器人",
            "人形机器人",
            "具身智能",
            "工业机器人",
            "自动化",
            "传感器",
        ],
    },
    CatalogEntry {
        name: "Tom's Hardware",
        site_url: "https://www.tomshardware.com",
        feed_url: "https://www.tomshardware.com/feeds/all",
        tags: &["硬件", "半导体", "芯片"],
        keywords: &[
            "tomshardware",
            "hardware",
            "semiconductor",
            "chip",
            "gpu",
            "cpu",
            "dram",
            "nand",
            "ssd",
            "hbm",
            "芯片",
            "半导体",
            "存储",
            "硬件",
        ],
    },
    CatalogEntry {
        name: "Semiconductor Engineering",
        site_url: "https://semiengineering.com",
        feed_url: "https://semiengineering.com/feed/",
        tags: &["半导体", "芯片", "存储"],
        keywords: &[
            "semiconductor",
            "semi",
            "chip",
            "dram",
            "nand",
            "hbm",
            "packaging",
            "eda",
            "foundry",
            "半导体",
            "芯片",
            "存储",
            "存储芯片",
            "封装",
            "光刻",
        ],
    },
    CatalogEntry {
        name: "Hacker News Frontpage",
        site_url: "https://news.ycombinator.com",
        feed_url: "https://hnrss.org/frontpage",
        tags: &["科技", "开源", "极客"],
        keywords: &[
            "hacker news",
            "hn",
            "开源",
            "编程",
            "科技",
            "创业",
            "ai",
            "llm",
            "工程",
            "硬件",
            "安全",
        ],
    },
    CatalogEntry {
        name: "arXiv cs.AI",
        site_url: "https://arxiv.org/list/cs.AI/recent",
        feed_url: "https://rss.arxiv.org/rss/cs.AI",
        tags: &["AI", "学术论文", "arXiv"],
        keywords: &[
            "arxiv",
            "cs.ai",
            "ai",
            "人工智能",
            "大模型",
            "llm",
            "agent",
            "论文",
            "学术",
            "科研",
        ],
    },
    CatalogEntry {
        name: "arXiv cs.CL",
        site_url: "https://arxiv.org/list/cs.CL/recent",
        feed_url: "https://rss.arxiv.org/rss/cs.CL",
        tags: &["LLM", "NLP", "arXiv"],
        keywords: &[
            "arxiv",
            "cs.cl",
            "llm",
            "nlp",
            "大模型",
            "语言模型",
            "人工智能",
            "ai",
            "论文",
            "学术",
        ],
    },
    CatalogEntry {
        name: "arXiv cs.RO",
        site_url: "https://arxiv.org/list/cs.RO/recent",
        feed_url: "https://rss.arxiv.org/rss/cs.RO",
        tags: &["机器人", "具身智能", "arXiv"],
        keywords: &[
            "arxiv",
            "cs.ro",
            "robotics",
            "robot",
            "vla",
            "机器人",
            "具身智能",
            "论文",
            "学术",
            "机械臂",
        ],
    },
    CatalogEntry {
        name: "Lilian Weng Blog",
        site_url: "https://lilianweng.github.io",
        feed_url: "https://lilianweng.github.io/index.xml",
        tags: &["AI", "深度博客", "Agent"],
        keywords: &[
            "lilian weng",
            "ai",
            "llm",
            "agent",
            "深度学习",
            "大模型",
            "强化学习",
            "技术博客",
            "论文",
        ],
    },
    CatalogEntry {
        name: "Simon Willison Weblog",
        site_url: "https://simonwillison.net",
        feed_url: "https://simonwillison.net/atom/everything/",
        tags: &["AI", "工程博客", "开源"],
        keywords: &[
            "simon willison",
            "ai",
            "llm",
            "大模型",
            "开源",
            "工程",
            "sqlite",
            "python",
            "工具",
            "agent",
        ],
    },
    CatalogEntry {
        name: "GitHub Blog",
        site_url: "https://github.blog",
        feed_url: "https://github.blog/feed/",
        tags: &["开源", "工程", "开发者"],
        keywords: &[
            "github", "开源", "工程", "开发", "copilot", "编程", "软件", "安全", "ai",
        ],
    },
    CatalogEntry {
        name: "Cloudflare Blog",
        site_url: "https://blog.cloudflare.com",
        feed_url: "https://blog.cloudflare.com/rss/",
        tags: &["工程架构", "基础设施", "安全"],
        keywords: &[
            "cloudflare",
            "工程",
            "网络",
            "安全",
            "架构",
            "云原生",
            "基础设施",
            "ai",
            "系统",
        ],
    },
    CatalogEntry {
        name: "NVIDIA Blog",
        site_url: "https://blogs.nvidia.com",
        feed_url: "https://blogs.nvidia.com/feed/",
        tags: &["GPU", "算力", "AI", "自动驾驶"],
        keywords: &[
            "nvidia",
            "英伟达",
            "gpu",
            "算力",
            "芯片",
            "半导体",
            "自动驾驶",
            "无人驾驶",
            "智驾",
            "机器人",
            "具身智能",
            "ai",
        ],
    },
    CatalogEntry {
        name: "Electrek",
        site_url: "https://electrek.co",
        feed_url: "https://electrek.co/feed/",
        tags: &["新能源车", "自动驾驶", "电池"],
        keywords: &[
            "electrek",
            "ev",
            "新能源车",
            "电动车",
            "特斯拉",
            "tesla",
            "fsd",
            "自动驾驶",
            "无人驾驶",
            "智驾",
            "电池",
            "固态电池",
        ],
    },
    CatalogEntry {
        name: "InsideEVs",
        site_url: "https://insideevs.com",
        feed_url: "https://insideevs.com/rss/news/all/",
        tags: &["电动汽车", "自动驾驶", "车企"],
        keywords: &[
            "insideevs",
            "ev",
            "电动汽车",
            "新能源车",
            "自动驾驶",
            "无人驾驶",
            "智驾",
            "车企",
            "电池",
            "充电",
        ],
    },
    CatalogEntry {
        name: "arXiv cs.CV",
        site_url: "https://arxiv.org/list/cs.CV/recent",
        feed_url: "https://rss.arxiv.org/rss/cs.CV",
        tags: &["计算机视觉", "多模态", "自动驾驶", "arXiv"],
        keywords: &[
            "arxiv",
            "cs.cv",
            "cv",
            "计算机视觉",
            "视觉",
            "感知",
            "自动驾驶",
            "无人驾驶",
            "激光雷达",
            "多模态",
            "论文",
            "学术",
        ],
    },
    CatalogEntry {
        name: "TechCrunch",
        site_url: "https://techcrunch.com",
        feed_url: "https://techcrunch.com/feed/",
        tags: &["科技商业", "创投", "AI", "自动驾驶"],
        keywords: &[
            "techcrunch",
            "科技",
            "商业",
            "创投",
            "融资",
            "ai",
            "llm",
            "自动驾驶",
            "无人驾驶",
            "robotaxi",
            "机器人",
            "创业",
        ],
    },
    CatalogEntry {
        name: "The Verge",
        site_url: "https://www.theverge.com",
        feed_url: "https://www.theverge.com/rss/index.xml",
        tags: &["科技", "消费电子", "AI", "汽车"],
        keywords: &[
            "verge",
            "科技",
            "消费电子",
            "硬件",
            "ai",
            "汽车",
            "电动车",
            "自动驾驶",
            "苹果",
            "手机",
        ],
    },
    CatalogEntry {
        name: "Ars Technica",
        site_url: "https://arstechnica.com",
        feed_url: "https://feeds.arstechnica.com/arstechnica/index",
        tags: &["深度科技", "硬件", "航天", "AI"],
        keywords: &[
            "ars technica",
            "科技",
            "硬件",
            "芯片",
            "半导体",
            "ai",
            "安全",
            "航天",
            "汽车",
            "自动驾驶",
            "科学",
        ],
    },
    CatalogEntry {
        name: "Nature News",
        site_url: "https://www.nature.com/news",
        feed_url: "https://www.nature.com/nature.rss",
        tags: &["前沿科学", "生物医疗", "科研"],
        keywords: &[
            "nature",
            "科学",
            "科研",
            "生物",
            "医疗",
            "医药",
            "生命科学",
            "ai",
            "物理",
            "材料",
            "前沿科技",
        ],
    },
    CatalogEntry {
        name: "Kubernetes Blog",
        site_url: "https://kubernetes.io/blog/",
        feed_url: "https://kubernetes.io/feed.xml",
        tags: &["云原生", "工程架构", "开源"],
        keywords: &[
            "kubernetes",
            "k8s",
            "云原生",
            "devops",
            "开源",
            "工程",
            "架构",
            "基础设施",
            "容器",
        ],
    },
    CatalogEntry {
        name: "BleepingComputer",
        site_url: "https://www.bleepingcomputer.com",
        feed_url: "https://www.bleepingcomputer.com/feed/",
        tags: &["网络安全", "漏洞", "安全"],
        keywords: &[
            "bleepingcomputer",
            "security",
            "cyber",
            "安全",
            "网络安全",
            "漏洞",
            "攻防",
            "勒索",
            "系统",
        ],
    },
    // 补充多领域实测源（科技 / 体育 / 游戏 / 政经 / 娱乐）
    CatalogEntry {
        name: "Wired",
        site_url: "https://www.wired.com",
        feed_url: "https://www.wired.com/feed/rss",
        tags: &["科技", "全球"],
        keywords: &["wired", "科技", "ai", "商业", "文化", "安全", "科学"],
    },
    CatalogEntry {
        name: "BBC Technology",
        site_url: "https://www.bbc.com/news/technology",
        feed_url: "https://feeds.bbci.co.uk/news/technology/rss.xml",
        tags: &["科技", "全球"],
        keywords: &["bbc", "technology", "科技", "ai", "互联网", "安全", "数码"],
    },
    CatalogEntry {
        name: "Bloomberg Technology",
        site_url: "https://www.bloomberg.com/technology",
        feed_url: "https://www.bloomberg.com/feeds/technology/news.rss",
        tags: &["科技", "全球", "商业"],
        keywords: &[
            "bloomberg",
            "科技",
            "商业",
            "半导体",
            "ai",
            "芯片",
            "财报",
            "融资",
        ],
    },
    CatalogEntry {
        name: "量子位",
        site_url: "https://www.qbitai.com",
        feed_url: "https://www.qbitai.com/feed",
        tags: &["科技", "中国大陆", "AI"],
        keywords: &[
            "量子位",
            "qbitai",
            "ai",
            "大模型",
            "人工智能",
            "自动驾驶",
            "机器人",
            "科技",
        ],
    },
    CatalogEntry {
        name: "钛媒体",
        site_url: "https://www.tmtpost.com",
        feed_url: "https://www.tmtpost.com/rss",
        tags: &["科技", "中国大陆", "商业"],
        keywords: &[
            "钛媒体",
            "tmtpost",
            "科技",
            "商业",
            "创投",
            "ai",
            "汽车",
            "半导体",
        ],
    },
    CatalogEntry {
        name: "虎嗅",
        site_url: "https://www.huxiu.com",
        feed_url: "https://rsshub.rssforever.com/huxiu/article",
        tags: &["科技", "中国大陆", "商业"],
        keywords: &[
            "虎嗅",
            "huxiu",
            "科技",
            "商业",
            "消费",
            "互联网",
            "汽车",
            "财经",
        ],
    },
    CatalogEntry {
        name: "BBC Sport",
        site_url: "https://www.bbc.com/sport",
        feed_url: "https://feeds.bbci.co.uk/sport/rss.xml",
        tags: &["体育", "全球"],
        keywords: &[
            "体育", "sport", "sports", "bbc", "赛事", "足球", "网球", "f1", "奥运",
        ],
    },
    CatalogEntry {
        name: "BBC Football",
        site_url: "https://www.bbc.com/sport/football",
        feed_url: "https://feeds.bbci.co.uk/sport/football/rss.xml",
        tags: &["体育", "全球", "足球"],
        keywords: &[
            "体育",
            "足球",
            "football",
            "soccer",
            "英超",
            "欧冠",
            "世界杯",
            "bbc",
        ],
    },
    CatalogEntry {
        name: "The Athletic",
        site_url: "https://www.nytimes.com/athletic/",
        feed_url: "https://theathletic.com/rss-feed/",
        tags: &["体育", "全球"],
        keywords: &[
            "体育", "sport", "nba", "nfl", "足球", "篮球", "athletic", "赛事",
        ],
    },
    CatalogEntry {
        name: "Yahoo Sports",
        site_url: "https://sports.yahoo.com",
        feed_url: "https://sports.yahoo.com/general/news/rss/",
        tags: &["体育", "全球"],
        keywords: &[
            "体育", "sports", "nba", "mlb", "nfl", "篮球", "棒球", "yahoo",
        ],
    },
    CatalogEntry {
        name: "Sky Sports",
        site_url: "https://www.skysports.com",
        feed_url: "https://www.skysports.com/rss/12040",
        tags: &["体育", "全球"],
        keywords: &["体育", "sports", "足球", "英超", "f1", "sky", "赛事"],
    },
    CatalogEntry {
        name: "中新网体育",
        site_url: "https://www.chinanews.com.cn/sports/",
        feed_url: "https://www.chinanews.com.cn/rss/sports.xml",
        tags: &["体育", "中国大陆"],
        keywords: &[
            "体育",
            "中国体育",
            "足球",
            "篮球",
            "乒乓球",
            "羽毛球",
            "赛事",
            "中新网",
        ],
    },
    CatalogEntry {
        name: "IGN",
        site_url: "https://www.ign.com",
        feed_url: "https://www.ign.com/rss/v2/articles/feed",
        tags: &["游戏", "全球"],
        keywords: &[
            "游戏",
            "game",
            "gaming",
            "ign",
            "主机",
            "steam",
            "任天堂",
            "ps5",
            "xbox",
            "评测",
        ],
    },
    CatalogEntry {
        name: "PC Gamer",
        site_url: "https://www.pcgamer.com",
        feed_url: "https://www.pcgamer.com/rss/",
        tags: &["游戏", "全球"],
        keywords: &["游戏", "game", "gaming", "pc", "steam", "显卡", "pcgamer"],
    },
    CatalogEntry {
        name: "Eurogamer",
        site_url: "https://www.eurogamer.net",
        feed_url: "https://www.eurogamer.net/feed",
        tags: &["游戏", "全球"],
        keywords: &[
            "游戏",
            "game",
            "gaming",
            "eurogamer",
            "主机",
            "独立游戏",
            "评测",
        ],
    },
    CatalogEntry {
        name: "Polygon",
        site_url: "https://www.polygon.com",
        feed_url: "https://www.polygon.com/rss/index.xml",
        tags: &["游戏", "全球"],
        keywords: &["游戏", "game", "gaming", "polygon", "娱乐", "影视", "动漫"],
    },
    CatalogEntry {
        name: "Kotaku",
        site_url: "https://kotaku.com",
        feed_url: "https://kotaku.com/rss",
        tags: &["游戏", "全球"],
        keywords: &["游戏", "game", "gaming", "kotaku", "主机", "任天堂", "业界"],
    },
    CatalogEntry {
        name: "Rock, Paper, Shotgun",
        site_url: "https://www.rockpapershotgun.com",
        feed_url: "https://www.rockpapershotgun.com/feed/",
        tags: &["游戏", "全球"],
        keywords: &["游戏", "game", "pc", "steam", "独立游戏", "rps"],
    },
    CatalogEntry {
        name: "3DM 新闻中心",
        site_url: "https://www.3dmgame.com",
        feed_url: "https://rsshub.rssforever.com/3dmgame/news",
        tags: &["游戏", "中国大陆"],
        keywords: &["游戏", "3dm", "单机", "steam", "电竞", "主机", "国产游戏"],
    },
    CatalogEntry {
        name: "BBC Politics",
        site_url: "https://www.bbc.com/news/politics",
        feed_url: "https://feeds.bbci.co.uk/news/politics/rss.xml",
        tags: &["政经", "全球", "政治"],
        keywords: &["政经", "政治", "政策", "国际", "地缘", "politics", "bbc"],
    },
    CatalogEntry {
        name: "BBC Business",
        site_url: "https://www.bbc.com/news/business",
        feed_url: "https://feeds.bbci.co.uk/news/business/rss.xml",
        tags: &["政经", "全球", "商业"],
        keywords: &["政经", "经济", "商业", "金融", "宏观", "business", "bbc"],
    },
    CatalogEntry {
        name: "New York Times - Business",
        site_url: "https://www.nytimes.com/section/business",
        feed_url: "https://rss.nytimes.com/services/xml/rss/nyt/Business.xml",
        tags: &["政经", "全球", "商业"],
        keywords: &["政经", "商业", "经济", "金融", "美联储", "nyt", "business"],
    },
    CatalogEntry {
        name: "Bloomberg Politics",
        site_url: "https://www.bloomberg.com/politics",
        feed_url: "https://www.bloomberg.com/feeds/politics/news.rss",
        tags: &["政经", "全球", "政治"],
        keywords: &[
            "政经",
            "政治",
            "政策",
            "关税",
            "国际",
            "bloomberg",
            "politics",
        ],
    },
    CatalogEntry {
        name: "Bloomberg Markets",
        site_url: "https://www.bloomberg.com/markets",
        feed_url: "https://www.bloomberg.com/feeds/markets/news.rss",
        tags: &["政经", "全球", "金融"],
        keywords: &[
            "政经",
            "金融",
            "股市",
            "美股",
            "债券",
            "汇率",
            "宏观",
            "bloomberg",
            "markets",
        ],
    },
    CatalogEntry {
        name: "Politico",
        site_url: "https://www.politico.com",
        feed_url: "https://rss.politico.com/politics-news.xml",
        tags: &["政经", "全球", "政治"],
        keywords: &["政经", "政治", "政策", "法案", "白宫", "欧洲", "politico"],
    },
    CatalogEntry {
        name: "The Economist - Business",
        site_url: "https://www.economist.com/business",
        feed_url: "http://www.economist.com/rss/business_rss.xml",
        tags: &["政经", "全球", "商业"],
        keywords: &[
            "政经",
            "经济",
            "商业",
            "经济学人",
            "economist",
            "宏观",
            "产业",
        ],
    },
    CatalogEntry {
        name: "华尔街见闻",
        site_url: "https://wallstreetcn.com",
        feed_url: "https://feed.wallstreetcn.com/wallstreetcn/news/global",
        tags: &["政经", "中国大陆", "金融"],
        keywords: &[
            "政经",
            "财经",
            "金融",
            "宏观",
            "a股",
            "美股",
            "央行",
            "华尔街见闻",
        ],
    },
    CatalogEntry {
        name: "第一财经",
        site_url: "https://www.yicai.com",
        feed_url: "https://rsshub.rssforever.com/yicai/latest",
        tags: &["政经", "中国大陆", "财经"],
        keywords: &["政经", "财经", "宏观", "经济", "政策", "股市", "第一财经"],
    },
    CatalogEntry {
        name: "BBC Entertainment & Arts",
        site_url: "https://www.bbc.com/news/entertainment_and_arts",
        feed_url: "https://feeds.bbci.co.uk/news/entertainment_and_arts/rss.xml",
        tags: &["娱乐", "全球"],
        keywords: &[
            "娱乐",
            "影视",
            "音乐",
            "文化",
            "艺术",
            "entertainment",
            "bbc",
        ],
    },
    CatalogEntry {
        name: "The Hollywood Reporter",
        site_url: "https://www.hollywoodreporter.com",
        feed_url: "https://www.hollywoodreporter.com/feed/",
        tags: &["娱乐", "全球", "影视"],
        keywords: &[
            "娱乐",
            "电影",
            "影视",
            "好莱坞",
            "流媒体",
            "hollywood",
            "剧集",
        ],
    },
    CatalogEntry {
        name: "TMZ",
        site_url: "https://www.tmz.com",
        feed_url: "https://www.tmz.com/rss.xml",
        tags: &["娱乐", "全球"],
        keywords: &["娱乐", "明星", "八卦", "tmz", "entertainment"],
    },
    CatalogEntry {
        name: "Variety",
        site_url: "https://variety.com",
        feed_url: "https://variety.com/feed/",
        tags: &["娱乐", "全球", "影视"],
        keywords: &[
            "娱乐",
            "影视",
            "电影",
            "票房",
            "好莱坞",
            "流媒体",
            "variety",
        ],
    },
];

/// 归一化订阅地址，用于跨来源去重与已订阅判定
pub fn normalize_feed_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = reqwest::Url::parse(trimmed) else {
        return trimmed.trim_end_matches('/').to_ascii_lowercase();
    };
    parsed.set_fragment(None);
    let mut s = parsed.to_string();
    // 保留根路径 `/` 之外的末尾斜杠统一去除，避免 https://a.com/feed 与 https://a.com/feed/ 重复
    if parsed.path().len() > 1 && s.ends_with('/') {
        s.pop();
    }
    s
}

fn ensure_http_url(url: &str) -> Result<reqwest::Url, String> {
    let trimmed = url.trim();
    let parsed = reqwest::Url::parse(trimmed).map_err(|e| format!("无效的网址：{e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!("仅支持 http/https 协议，不支持 {other}://")),
    }
}

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))
}

async fn fetch_text_limited(url: &str, accept: &str) -> Result<(String, String, String), String> {
    ensure_http_url(url)?;
    let client = build_client()?;
    let mut res = client
        .get(url.trim())
        .header("Accept", accept)
        .send()
        .await
        .map_err(|e| format!("请求失败: {e}"))?;

    let status = res.status();
    let final_url = res.url().to_string();
    if !status.is_success() {
        return Err(format!("返回状态码 {status}"));
    }

    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();

    let mut body = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|e| format!("读取响应失败: {e}"))?
    {
        let remaining = MAX_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        if chunk.len() > remaining {
            body.extend_from_slice(&chunk[..remaining]);
            break;
        }
        body.extend_from_slice(&chunk);
        if body.len() >= MAX_BODY_BYTES {
            break;
        }
    }

    if body.iter().take(1024).any(|b| *b == 0) {
        return Err("响应为二进制内容，非文本或 XML".to_string());
    }

    let text = String::from_utf8_lossy(&body).to_string();
    Ok((final_url, content_type, text))
}

/// 判断响应是否直接是 RSS / Atom XML
fn looks_like_feed(content_type: &str, body: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("application/rss")
        || ct.contains("application/atom")
        || ct.contains("text/xml")
        || ct.contains("application/xml")
        || ct.contains("+xml")
    {
        return true;
    }
    let head = body
        .trim_start_matches('\u{feff}')
        .trim_start()
        .chars()
        .take(128)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("<?xml")
        || head.starts_with("<rss")
        || head.starts_with("<feed")
        || head.starts_with("<rdf:rdf")
}

/// 从 RSS <channel><title> 或 Atom <feed><title> 中提取频道标题（不进入 item/entry）
pub fn extract_feed_title(xml: &str) -> Option<String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut buf = Vec::new();
    let mut in_container = false;
    let mut in_item = false;
    let mut in_title = false;
    let mut title = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(event)) => {
                let raw = String::from_utf8_lossy(event.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw).to_ascii_lowercase();
                match local.as_str() {
                    "channel" | "feed" => in_container = true,
                    "item" | "entry" => {
                        in_item = true;
                        if !title.trim().is_empty() {
                            break;
                        }
                    }
                    "title" if in_container && !in_item && title.is_empty() => {
                        in_title = true;
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(event)) if in_title => {
                if let Ok(text) = event.unescape() {
                    title.push_str(&text);
                }
            }
            Ok(Event::CData(event)) if in_title => {
                title.push_str(&String::from_utf8_lossy(&event));
            }
            Ok(Event::End(event)) => {
                let raw = String::from_utf8_lossy(event.name().as_ref()).to_string();
                let local = raw.rsplit(':').next().unwrap_or(&raw).to_ascii_lowercase();
                if local == "title" && in_title {
                    in_title = false;
                    if !title.trim().is_empty() {
                        break;
                    }
                } else if local == "item" || local == "entry" {
                    in_item = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
        buf.clear();
    }

    let cleaned = strip_html(&title).trim().to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn is_generic_link_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "rss" | "atom" | "feed" | "rss feed" | "atom feed" | "rss 2.0" | "xml"
    )
}

fn host_fallback(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "RSS 订阅源".to_string())
}

fn origin_site_url(url: &str) -> String {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return url.to_string();
    };
    let Some(host) = parsed.host_str() else {
        return url.to_string();
    };
    match parsed.port() {
        Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
        None => format!("{}://{}", parsed.scheme(), host),
    }
}

/// 从已拉取的 XML 正文校验并组装 DiscoveredFeed
fn build_validated_feed(
    xml: &str,
    final_url: &str,
    fallback_name: Option<&str>,
    site_url: Option<&str>,
    tags: Vec<String>,
    origin: &str,
) -> Result<DiscoveredFeed, String> {
    let entries = rss::parse_entries(xml)?;
    let valid: Vec<rss::ParsedEntry> = entries
        .into_iter()
        .filter(|entry| {
            let has_title = !entry.title.trim().is_empty();
            let has_link = !entry.link.trim().is_empty()
                || entry.guid.trim().starts_with("http://")
                || entry.guid.trim().starts_with("https://");
            has_title && has_link
        })
        .collect();

    if valid.is_empty() {
        return Err("订阅源解析成功但未包含有效条目（缺少标题或链接）".to_string());
    }

    let channel_title = extract_feed_title(xml);
    let fallback = fallback_name.map(str::trim).filter(|s| !s.is_empty());

    // 名称选择：catalog 场景优先使用人工整理的中文名；sniff/direct 若 fallback 过于泛化（如 "RSS"），优先使用频道标题
    let name = match (origin, fallback, channel_title.as_deref()) {
        ("catalog", Some(fb), _) => fb.to_string(),
        (_, Some(fb), Some(ch)) if is_generic_link_title(fb) => ch.to_string(),
        (_, Some(fb), _) => fb.to_string(),
        (_, None, Some(ch)) => ch.to_string(),
        _ => host_fallback(final_url),
    };

    let latest = &valid[0];
    let site = site_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| origin_site_url(final_url));

    Ok(DiscoveredFeed {
        name,
        url: final_url.to_string(),
        site_url: site,
        tags,
        item_count: valid.len(),
        latest_title: latest.title.trim().to_string(),
        latest_published_at: latest.published_at.trim().to_string(),
        already_subscribed: false,
        origin: origin.to_string(),
    })
}

/// 确定性的 HTML `<link>` 订阅链接嗅探器：
/// 大小写不敏感扫描，兼容未严格闭合的 HTML5 标签，自动基于 base_url 解析相对/根/协议相对路径并去重。
pub fn extract_feed_links(html: &str, base_url: &str) -> Vec<(String, String)> {
    let Ok(base) = reqwest::Url::parse(base_url.trim()) else {
        return Vec::new();
    };

    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut cursor = 0usize;
    let mut results: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    while cursor < len {
        // 寻找下一个 '<'
        let Some(rel_lt) = html[cursor..].find('<') else {
            break;
        };
        let lt = cursor + rel_lt;
        let rest = &html[lt + 1..];

        // 跳过 HTML 注释 <!-- ... -->
        if rest.starts_with("!--") {
            if let Some(end_comment) = rest.find("-->") {
                cursor = lt + 1 + end_comment + 3;
            } else {
                break;
            }
            continue;
        }

        // 检查是否为 <link 开头且紧跟空白字符（防止匹配 <linkx>）
        if rest.len() >= 5
            && rest[..4].eq_ignore_ascii_case("link")
            && rest.as_bytes()[4].is_ascii_whitespace()
        {
            // 找到该标签结束 '>'（考虑引号内部可能出现 '>'）
            let tag_body_start = lt + 5;
            let Some(tag_end) = find_tag_end(html, tag_body_start) else {
                break;
            };
            let attr_str = &html[tag_body_start..tag_end];
            let attrs = parse_html_attrs(attr_str);

            let rel = attrs.get("rel").map(String::as_str).unwrap_or("");
            let has_alternate = rel
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case("alternate"));

            if has_alternate {
                let typ = attrs
                    .get("type")
                    .map(|v| v.to_ascii_lowercase())
                    .unwrap_or_default();
                let href = attrs.get("href").map(|v| v.trim()).unwrap_or("");
                let href_lower = href.to_ascii_lowercase();

                let is_feed_type = typ.contains("application/rss+xml")
                    || typ.contains("application/atom+xml")
                    || (typ.contains("xml")
                        && (href_lower.contains("rss")
                            || href_lower.contains("atom")
                            || href_lower.contains("feed")));

                if is_feed_type && !href.is_empty() {
                    if let Ok(resolved) = base.join(href) {
                        if matches!(resolved.scheme(), "http" | "https") {
                            let resolved_str = resolved.to_string();
                            let norm = normalize_feed_url(&resolved_str);
                            if seen.insert(norm) {
                                let title = attrs
                                    .get("title")
                                    .map(|v| v.trim().to_string())
                                    .unwrap_or_default();
                                results.push((resolved_str, title));
                            }
                        }
                    }
                }
            }

            cursor = tag_end + 1;
        } else {
            cursor = lt + 1;
        }
    }

    results
}

fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
        i += 1;
    }
    None
}

fn parse_html_attrs(input: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        while i < len && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= len {
            break;
        }

        let name_start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let name = input[name_start..i].to_ascii_lowercase();
        if name.is_empty() {
            i += 1;
            continue;
        }

        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        if i < len && bytes[i] == b'=' {
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }
            let raw_val = if bytes[i] == b'"' || bytes[i] == b'\'' {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < len && bytes[i] != q {
                    i += 1;
                }
                let val = &input[val_start..i];
                if i < len {
                    i += 1;
                }
                val
            } else {
                let val_start = i;
                while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                input[val_start..i].trim_end_matches('/')
            };
            attrs.insert(name, decode_basic_entities(raw_val));
        } else {
            attrs.insert(name, String::new());
        }
    }

    attrs
}

fn decode_basic_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// 单源实测校验：仅允许 http/https，8 秒超时，2MB 上限，必须解析出至少 1 条有效条目。
pub async fn validate_feed_url(
    url: &str,
    fallback_name: Option<&str>,
    site_url: Option<&str>,
    tags: Vec<String>,
    origin: &str,
) -> Result<DiscoveredFeed, String> {
    let (final_url, _content_type, body) = fetch_text_limited(
        url,
        "application/rss+xml, application/atom+xml, application/xml, text/xml;q=0.9, */*;q=0.5",
    )
    .await?;

    build_validated_feed(&body, &final_url, fallback_name, site_url, tags, origin)
}

/// 单网页探测：直连即合法源则返回 direct；否则嗅探 HTML `<link>`，失败则回退常见约定路径。
pub async fn discover_from_url(
    url: &str,
    existing_urls: &[String],
) -> Result<Vec<DiscoveredFeed>, String> {
    let existing_set: HashSet<String> = existing_urls
        .iter()
        .map(|u| normalize_feed_url(u))
        .collect();

    let (final_url, content_type, body) = fetch_text_limited(
        url,
        "application/rss+xml, application/atom+xml, text/html, application/xhtml+xml, application/xml;q=0.9, */*;q=0.5",
    )
    .await?;

    // 1. 若目标本身就是合法 RSS/Atom，直接作为 direct 返回
    if looks_like_feed(&content_type, &body) {
        if let Ok(mut feed) =
            build_validated_feed(&body, &final_url, None, None, Vec::new(), "direct")
        {
            feed.already_subscribed = existing_set.contains(&normalize_feed_url(&feed.url));
            return Ok(vec![feed]);
        }
    }

    // 2. 从 HTML 提取 <link rel="alternate"> 候选（最多前 4 个）并发验证
    let sniffed = extract_feed_links(&body, &final_url);
    if !sniffed.is_empty() {
        let verified = verify_candidates_concurrent(
            sniffed
                .into_iter()
                .take(4)
                .map(|(feed_url, title)| {
                    let fb = if title.is_empty() { None } else { Some(title) };
                    (feed_url, fb, Some(final_url.clone()), Vec::new(), "sniff")
                })
                .collect(),
            &existing_set,
            3,
        )
        .await;
        if !verified.is_empty() {
            return Ok(verified);
        }
    }

    // 3. 回退：对站点根路径并发探测常见约定路径
    let base_origin = origin_site_url(&final_url);
    let fallback_candidates: Vec<_> = COMMON_FEED_PATHS
        .iter()
        .map(|path| {
            (
                format!("{base_origin}{path}"),
                None,
                Some(final_url.clone()),
                Vec::new(),
                "sniff",
            )
        })
        .collect();

    let verified = verify_candidates_concurrent(fallback_candidates, &existing_set, 3).await;
    Ok(verified)
}

async fn verify_candidates_concurrent(
    candidates: Vec<(
        String,
        Option<String>,
        Option<String>,
        Vec<String>,
        &'static str,
    )>,
    existing_set: &HashSet<String>,
    max_take: usize,
) -> Vec<DiscoveredFeed> {
    let mut join_set = tokio::task::JoinSet::new();
    for (idx, (feed_url, fallback_name, site_url, tags, origin)) in
        candidates.into_iter().enumerate()
    {
        join_set.spawn(async move {
            let res = validate_feed_url(
                &feed_url,
                fallback_name.as_deref(),
                site_url.as_deref(),
                tags,
                origin,
            )
            .await;
            (idx, res)
        });
    }

    let mut ok_list: Vec<(usize, DiscoveredFeed)> = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, Ok(mut feed))) = joined {
            feed.already_subscribed = existing_set.contains(&normalize_feed_url(&feed.url));
            ok_list.push((idx, feed));
        }
    }
    ok_list.sort_by_key(|(idx, _)| *idx);

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (_, feed) in ok_list {
        let norm = normalize_feed_url(&feed.url);
        if seen.insert(norm) {
            out.push(feed);
            if out.len() >= max_take {
                break;
            }
        }
    }
    out
}

/// 领域同义词扩展，提升中文主题匹配内置中英文目录的召回率
fn expand_topic_tokens(topic: &str) -> (Vec<String>, Vec<String>) {
    let lower = topic.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let mut direct: Vec<String> = vec![lower.clone()];
    for part in lower.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | '，'
                    | '、'
                    | '/'
                    | '|'
                    | ';'
                    | '；'
                    | ':'
                    | '：'
                    | '+'
                    | '-'
                    | '_'
                    | '（'
                    | '）'
                    | '('
                    | ')'
            )
    }) {
        let part = part.trim();
        if part.chars().count() >= 2 && !direct.iter().any(|existing| existing == part) {
            direct.push(part.to_string());
        }
    }

    const SYNONYMS: &[(&[&str], &[&str])] = &[
        (
            &[
                "机器人",
                "具身智能",
                "人形机器人",
                "机械臂",
                "具身",
                "robotics",
                "robot",
            ],
            &["机器人", "具身智能", "robotics", "robot", "cs.ro"],
        ),
        (
            &[
                "芯片",
                "半导体",
                "存储",
                "存储芯片",
                "内存",
                "显卡",
                "算力",
                "光刻",
                "晶圆",
                "dram",
                "nand",
                "hbm",
                "gpu",
                "cpu",
                "semiconductor",
            ],
            &[
                "半导体",
                "芯片",
                "存储",
                "硬件",
                "semiconductor",
                "hardware",
                "chip",
            ],
        ),
        (
            &[
                "大模型",
                "ai",
                "人工智能",
                "llm",
                "agent",
                "智能体",
                "多模态",
                "深度学习",
                "生成式",
                "算法",
            ],
            &["ai", "llm", "大模型", "人工智能", "cs.ai", "cs.cl", "agent"],
        ),
        (
            &["论文", "学术", "科研", "paper", "arxiv"],
            &["论文", "学术", "arxiv", "cs.ai", "cs.cl", "cs.ro"],
        ),
        (
            &[
                "开源",
                "工程",
                "架构",
                "编程",
                "开发",
                "后端",
                "前端",
                "软件",
                "云原生",
                "devops",
            ],
            &["开源", "工程", "架构", "编程", "软件", "github"],
        ),
        (
            &["科技", "商业", "创投", "创业", "数码", "互联网", "产品"],
            &["科技", "商业", "创业", "数码", "产品"],
        ),
        (
            &[
                "无人驾驶",
                "自动驾驶",
                "智驾",
                "智能驾驶",
                "智能汽车",
                "新能源车",
                "电动车",
                "车企",
                "robotaxi",
                "fsd",
                "autonomous",
                "ev",
            ],
            &[
                "自动驾驶",
                "无人驾驶",
                "新能源车",
                "电动车",
                "ev",
                "cs.ro",
                "cs.cv",
                "nvidia",
                "机器人",
            ],
        ),
        (
            &[
                "计算机视觉",
                "视觉",
                "感知",
                "激光雷达",
                "雷达",
                "多模态",
                "cv",
                "lidar",
                "vision",
            ],
            &["cs.cv", "视觉", "多模态", "自动驾驶", "机器人"],
        ),
        (
            &[
                "安全",
                "网络安全",
                "漏洞",
                "攻防",
                "黑客",
                "security",
                "cyber",
            ],
            &["安全", "security", "cloudflare", "github"],
        ),
        (
            &[
                "生物",
                "医疗",
                "医药",
                "生命科学",
                "科学",
                "材料",
                "物理",
                "nature",
                "bio",
                "med",
            ],
            &["生物", "科学", "nature", "科研", "前沿科技"],
        ),
    ];

    let mut expanded: Vec<String> = Vec::new();
    for (triggers, syns) in SYNONYMS {
        if triggers.iter().any(|t| lower.contains(t)) {
            for s in *syns {
                if !expanded.iter().any(|existing| existing == s) {
                    expanded.push((*s).to_string());
                }
            }
        }
    }

    (direct, expanded)
}

/// 纯函数：根据主题词从内置活跃目录中按命中度选出候选源
pub fn match_catalog(topic: &str, max_candidates: usize) -> Vec<CatalogEntry> {
    if max_candidates == 0 {
        return Vec::new();
    }
    let trimmed = topic.trim();
    if trimmed.is_empty() {
        return CATALOG.iter().copied().take(max_candidates).collect();
    }

    let (direct_tokens, expanded_tokens) = expand_topic_tokens(trimmed);
    let mut scored: Vec<(usize, usize, CatalogEntry)> = Vec::new();

    for (index, entry) in CATALOG.iter().enumerate() {
        let name_lower = entry.name.to_ascii_lowercase();
        let tags_lower: Vec<String> = entry.tags.iter().map(|t| t.to_ascii_lowercase()).collect();
        let kw_lower: Vec<String> = entry
            .keywords
            .iter()
            .map(|k| k.to_ascii_lowercase())
            .collect();

        let mut score = 0usize;
        for token in &direct_tokens {
            if name_lower.contains(token.as_str()) {
                score += 6;
            }
            if tags_lower
                .iter()
                .any(|t| t == token || t.contains(token.as_str()) || token.contains(t.as_str()))
            {
                score += 5;
            }
            if kw_lower
                .iter()
                .any(|k| k == token || k.contains(token.as_str()) || token.contains(k.as_str()))
            {
                score += 4;
            }
        }
        for syn in &expanded_tokens {
            if tags_lower
                .iter()
                .any(|t| t == syn || t.contains(syn.as_str()))
            {
                score += 3;
            }
            if kw_lower
                .iter()
                .any(|k| k == syn || k.contains(syn.as_str()))
            {
                score += 2;
            }
        }

        if score > 0 {
            scored.push((score, index, *entry));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(max_candidates)
        .map(|(_, _, entry)| entry)
        .collect()
}

/// 综合发现入口：并发探测用户/搜索给定的网站地址（最多 6 个）与主题匹配的内置目录源（最多 8 个），
/// 所有目录源均经过实测连通性校验，网络不通者静默过滤。
pub async fn discover_feeds(
    topic: Option<&str>,
    urls: &[String],
    existing_urls: &[String],
    max_results: usize,
) -> DiscoverFeedsResult {
    let existing_set: HashSet<String> = existing_urls
        .iter()
        .map(|u| normalize_feed_url(u))
        .collect();
    let existing_vec: Vec<String> = existing_urls.to_vec();

    // 1. 准备 URL 探测任务（最多 6 个，去重）
    let mut url_targets: Vec<String> = Vec::new();
    let mut seen_inputs: HashSet<String> = HashSet::new();
    for raw in urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_feed_url(trimmed);
        if seen_inputs.insert(norm) {
            url_targets.push(trimmed.to_string());
            if url_targets.len() >= 6 {
                break;
            }
        }
    }

    // 2. 准备目录验证任务（最多 8 个）
    let catalog_targets: Vec<CatalogEntry> = topic
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match_catalog(t, 8))
        .unwrap_or_default();

    let probed_count = url_targets.len() + catalog_targets.len();
    if probed_count == 0 {
        return DiscoverFeedsResult {
            probed_count: 0,
            verified_count: 0,
            failed_count: 0,
            feeds: Vec::new(),
        };
    }

    let mut join_set: tokio::task::JoinSet<(usize, Result<Vec<DiscoveredFeed>, String>)> =
        tokio::task::JoinSet::new();

    // URL 探测优先级 rank 0..6
    for (idx, target_url) in url_targets.into_iter().enumerate() {
        let existing_clone = existing_vec.clone();
        join_set.spawn(async move {
            let res = discover_from_url(&target_url, &existing_clone).await;
            (idx, res)
        });
    }

    // 目录验证优先级 rank 100..108（保持 match_catalog 的相关度顺序）
    for (idx, entry) in catalog_targets.into_iter().enumerate() {
        let tags: Vec<String> = entry.tags.iter().map(|t| (*t).to_string()).collect();
        join_set.spawn(async move {
            let res = validate_feed_url(
                entry.feed_url,
                Some(entry.name),
                Some(entry.site_url),
                tags,
                "catalog",
            )
            .await
            .map(|feed| vec![feed]);
            (100 + idx, res)
        });
    }

    let mut failed_count = 0usize;
    let mut collected: Vec<(usize, DiscoveredFeed)> = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok((rank, Ok(feeds))) if !feeds.is_empty() => {
                for mut feed in feeds {
                    feed.already_subscribed = existing_set.contains(&normalize_feed_url(&feed.url));
                    collected.push((rank, feed));
                }
            }
            Ok((_, Ok(_))) | Ok((_, Err(_))) | Err(_) => {
                failed_count += 1;
            }
        }
    }

    // 归一化去重：保留优先级更靠前（rank 更小）的结果
    collected.sort_by_key(|(rank, _)| *rank);
    let mut deduped: Vec<(usize, DiscoveredFeed)> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    for (rank, feed) in collected {
        let norm = normalize_feed_url(&feed.url);
        if seen_urls.insert(norm) {
            deduped.push((rank, feed));
        }
    }

    // 排序：未订阅优先 -> 相关性/来源顺位（rank 越小越靠前） -> 有效条目数多者靠前
    deduped.sort_by(|a, b| {
        a.1.already_subscribed
            .cmp(&b.1.already_subscribed)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| b.1.item_count.cmp(&a.1.item_count))
    });

    let verified_count = deduped.len();
    let feeds: Vec<DiscoveredFeed> = deduped
        .into_iter()
        .take(max_results.max(1))
        .map(|(_, feed)| feed)
        .collect();

    DiscoverFeedsResult {
        probed_count,
        verified_count,
        failed_count,
        feeds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_feed_links_handles_relative_root_protocol_relative_and_html5() {
        let html = r#"<!doctype html>
<html>
  <head>
    <LINK rel="stylesheet" href="/style.css">
    <link rel="alternate" type="application/rss+xml" title="主站 RSS" href="/rss.xml">
    <LINK REL="alternate" TYPE="application/atom+xml" TITLE="Blog Atom" href="blog/atom.xml" >
    <link rel="alternate" type="text/xml" title="协议相对" href="//cdn.example.com/feed/latest.xml">
    <link rel="alternate" type="application/rss+xml" title="重复路径" href="https://example.com/rss.xml/">
    <link rel="alternate" type="application/xml" title="非Feed XML" href="/sitemap.xml">
    <link rel="alternate" type="application/rss+xml" title="非法协议" href="javascript:alert(1)">
  </head>
</html>"#;

        let links = extract_feed_links(html, "https://example.com/posts/hello.html");
        assert_eq!(
            links.len(),
            3,
            "应精确提取 3 个有效且去重后的订阅链接：{links:?}"
        );
        assert_eq!(
            links[0],
            (
                "https://example.com/rss.xml".to_string(),
                "主站 RSS".to_string()
            )
        );
        assert_eq!(
            links[1],
            (
                "https://example.com/posts/blog/atom.xml".to_string(),
                "Blog Atom".to_string()
            )
        );
        assert_eq!(
            links[2],
            (
                "https://cdn.example.com/feed/latest.xml".to_string(),
                "协议相对".to_string()
            )
        );
    }

    #[test]
    fn match_catalog_expands_domain_synonyms() {
        let robotics = match_catalog("具身智能与人形机器人", 5);
        assert!(!robotics.is_empty(), "机器人主题应命中内置目录");
        let urls: Vec<&str> = robotics.iter().map(|e| e.feed_url).collect();
        assert!(
            urls.iter().any(|u| u.contains("robotics")
                || u.contains("cs.RO")
                || u.contains("therobotreport")),
            "应扩展命中 robotics / cs.RO 目录源：{urls:?}"
        );

        let chips = match_catalog("存储芯片与半导体", 5);
        assert!(!chips.is_empty(), "芯片半导体主题应命中内置目录");
        let chip_urls: Vec<&str> = chips.iter().map(|e| e.feed_url).collect();
        assert!(
            chip_urls.iter().any(|u| u.contains("semiengineering")
                || u.contains("tomshardware")
                || u.contains("ithome")),
            "应扩展命中半导体与硬件源：{chip_urls:?}"
        );

        let llm = match_catalog("AI 大模型", 6);
        let llm_urls: Vec<&str> = llm.iter().map(|e| e.feed_url).collect();
        assert!(
            llm_urls
                .iter()
                .any(|u| u.contains("huggingface") || u.contains("openai") || u.contains("cs.AI")),
            "应扩展命中 AI/LLM 源：{llm_urls:?}"
        );
    }

    #[test]
    fn build_validated_feed_extracts_title_and_rejects_empty() {
        let rss_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>测试科技频道</title>
  <item>
    <title>第一篇有效文章</title>
    <link>https://example.com/1</link>
    <pubDate>Mon, 24 Nov 2026 08:00:00 +0800</pubDate>
  </item>
</channel></rss>"#;

        let feed = build_validated_feed(
            rss_xml,
            "https://example.com/rss.xml",
            Some("RSS"),
            Some("https://example.com"),
            vec!["AI".to_string()],
            "sniff",
        )
        .unwrap();
        assert_eq!(
            feed.name, "测试科技频道",
            "泛化 fallback 应回退使用频道标题"
        );
        assert_eq!(feed.item_count, 1);
        assert_eq!(feed.latest_title, "第一篇有效文章");
        assert!(!feed.latest_published_at.is_empty());

        let empty_xml = r#"<rss version="2.0"><channel><title>空频道</title></channel></rss>"#;
        assert!(
            build_validated_feed(
                empty_xml,
                "https://example.com/empty.xml",
                None,
                None,
                vec![],
                "direct"
            )
            .is_err(),
            "无有效条目的空源必须拒绝"
        );
    }

    #[test]
    fn catalog_contains_over_twenty_unique_feeds() {
        assert!(CATALOG.len() >= 20 && CATALOG.len() <= 50);
        let mut seen = HashSet::new();
        for entry in CATALOG {
            assert!(entry.feed_url.starts_with("https://"));
            assert!(
                seen.insert(normalize_feed_url(entry.feed_url)),
                "目录源不能重复：{}",
                entry.feed_url
            );
        }
    }
}
