//! WowType 拼音引擎骨架。
//!
//! 流水线：
//! 输入预处理 -> 音节图 -> 束搜索（词典 + 二元 LM） -> 特征/线性打分 -> 候选。
//! LTR / 神经重排 / MixRank 只在接口上预留，尚未接入真实模型。

pub mod autospace;
pub mod beam;
pub mod calc;
pub mod clipboard;
pub mod convert;
pub mod datamark;
pub mod datetime;
pub mod devlog;
pub mod devlog_ffi;
pub mod emoji;
pub mod ffi;
pub mod fsutil;
pub mod graph;
pub mod learn;
pub mod lexicon;
mod lexstore;
pub mod llama;
pub mod lm;
pub mod nnlm;
pub mod platform;
pub mod preedit;
pub mod rank;
pub mod readings;
pub mod recent_emoji;
pub mod saver;
pub mod session;
pub mod session_ffi;
pub mod shuangpin;
pub mod stats;
pub mod stats_ffi;
pub mod syllable;
pub mod symbols;
#[cfg(feature = "sync")]
pub mod sync_ffi;
#[cfg(not(feature = "sync"))]
pub mod sync_stub;
pub mod train;
pub mod translate;
pub mod translate_ffi;
#[cfg(feature = "voice")]
pub mod voice_ffi;
#[cfg(not(feature = "voice"))]
pub mod voice_stub;
pub mod wordlm;
pub mod wubi;

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

pub use crate::beam::{beam_search, BeamConfig, BeamPath, BeamWord};
pub use crate::convert::Converter;
pub use crate::graph::{Edge, EdgeKind, GraphMode, GraphOptions, SyllableGraph};
pub use crate::learn::{LearnedLm, UserPairs};
pub use crate::lexicon::{
    FuzzyLexicon, LexEntry, Lexicon, MemoryLexicon, SyllableKey, UserLexicon,
};
pub use crate::lm::{ArpaLm, BigramLm, LanguageModel};
pub use crate::rank::{
    Feature, FeatureWeights, LinearRanker, LtrModel, Ranker, FEATURE_COUNT, FEATURE_NAMES,
};
pub use crate::syllable::{
    is_valid, parse, split, ParseError, ParsedInput, Syllable, SyllableId, SyllableQuery, SYLLABLES,
};

/// 最终候选。
#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    pub pinyin: String,
    pub score: f64,
    pub features: Feature,
    pub words: Vec<CandidateWord>,
    /// 这个候选用掉了原始输入的前多少字节。
    ///
    /// 整句候选等于输入长度；句首词候选（长句先选「你好」，剩下的接着打）更短，
    /// 前端上屏后应把剩余部分留在输入框里继续转换。
    pub consumed: usize,
}

/// 同一段组字里已经显示过的前缀。只保留最近 64 个，退格时取回原来的排序结果。
#[derive(Clone, Default)]
pub(crate) struct PinyinHistory {
    context: String,
    revision: (usize, usize),
    entries: std::collections::VecDeque<(String, std::time::Instant, Vec<Candidate>)>,
}

impl PinyinHistory {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}

/// 候选内的一个分词。
#[derive(Clone, Debug)]
pub struct CandidateWord {
    pub text: String,
    pub pinyin: String,
    pub freq: f64,
    pub known: bool,
}

/// 引擎配置。
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub beam: BeamConfig,
    pub max_candidates: usize,
    /// 全拼走不通时是否尝试简拼（zg -> 中国）。
    pub jianpin_fallback: bool,
    /// 是否启用模糊音（总开关）。
    pub fuzzy: bool,
    /// 打开的模糊音分组（`syllable::fuzzy::*` 位掩码），默认平翘舌 + 前后鼻音。
    pub fuzzy_groups: u32,
    /// 模糊音开着时，每用一处模糊音（一个声母或韵母）多出的代价（自然对数），越大越靠后。
    ///
    /// 默认 1.0：模糊读音的字词常用到精确读音的 e 倍（约 2.7 倍）以上才排到前面，差不多常用时精确读音在前。
    /// 以前是 2.5（要常用 12 倍），开了 in=ing 打 bin，「兵」排在「殡」「濒」后面、到了第 25 个（#429）。
    /// 会去开模糊音的多半就是分不清这几组音的人，打出来的是哪个音说明不了太多。
    /// 模糊音关着时的兜底（[`Engine::fuzzy_fallback`]）不用这个，用 [`FUZZY_FALLBACK_PENALTY`]。
    pub fuzzy_penalty: f64,
    /// 模糊音关着时的兜底：精确读音只能凑出硬拼的结果（yingai -> 因该），而按模糊音
    /// 是个常用词（应该）时，把这个词也给出来。见 [`Engine::fuzzy_fallback`]。
    pub fuzzy_fallback: bool,
    /// 是否使用双拼。
    pub shuangpin: bool,
    /// 双拼方案（自然码、小鹤……）。
    pub shuangpin_scheme: crate::shuangpin::Scheme,
    /// 双拼的简拼：每个键都是声母时（`sm` -> 什么）也当成只打了声母的全拼简拼。
    /// 同样的键按双拼读得通、有词时（小鹤的 `zg` 是 zeng），双拼读出来的排在前面，简拼的词只往后加，
    /// 见 [`Engine::shuangpin_candidates`]。还要 [`EngineConfig::jianpin_fallback`] 开着。
    pub shuangpin_abbrev: bool,
    /// 是否在候选末尾追加原始输入（英文/未登录串）。
    pub english_candidate: bool,
    /// 是否把候选转成繁体。
    pub traditional: bool,
    /// 选词达到阈值后自动加入用户词库。
    pub auto_learn: bool,
    /// 自动学习阈值（选多少次后进用户词库）。
    pub auto_learn_threshold: u32,
    /// 按错键纠错（相邻键、两键按反、多按/漏按）。双拼下不生效。
    pub typo_correction: bool,
    /// 用户习惯权重（倍率）：乘在选词热度上（排序特征 `history_hot_val` 和「选过的词提前」用的热度）。
    /// 默认 1.0，和以前一样；0.0 不按选词习惯排。基础词频、语言模型、搭配不受影响。
    /// 配置项 `HistoryWeight` 是百分比（100 对应这里 1.0，0–1000%）。
    pub history_weight: f32,
    /// 最后一个音节的补全（zhongg -> 中国、xiangqingjia 也出「想请教」）。只给评测、不变量检查关掉了对比用：
    /// 补全和纠错一样只能「加」候选（不变量 `completion-only-adds`）。
    pub completion: bool,
    /// 句首词候选最多几个（0 表示不给）。长句打错时可以先选开头的词。
    pub prefix_candidates: usize,
    /// 前面几页之后把剩下的词全补上（整个输入的同音词、句首词、单字），直到
    /// `max_candidates`。关掉时只给最可能的那几页。
    pub more_candidates: bool,
    /// 有神经语言模型时，按束搜索分数取前几条整句用它重排（0 表示不用）。
    pub nnlm_rerank: usize,
    /// 字级模型给整句打分时，「在这儿停下」（下一个是句子分隔或标点）的 log 概率乘几加进去（0 不加）。
    ///
    /// 字级模型只算每个字接在前面后面有多顺，不管句子停在这儿通不通：「周末的英语教」是「英语教学」的开头，
    /// 比「英语角」高 6 个 nat。用户打完一段才选，所以按「这串字，而且在这儿停下」的概率比较（权重 1 就是这个概率）。
    /// 只给 5 个音节以上的输入加（[`NNLM_MIN_SYLLABLES`]）：接着上文逐词打的短词后面往往还有话。
    pub nnlm_end_weight: f32,
}

/// 上文末尾和候选连起来本身是一个词（我 + 要 = 我要）时，上文排序特征至少给这么多
/// （自然对数，和语言模型的分数同一个尺度）。见 [`Engine::word_lm_context_score`]。
pub const MERGED_PAIR_SCORE: f64 = 1.5;

/// 分几次选出来的词，多长以内当成用户造的词（人名、术语、成语大多在四个字以内）。
pub const COMPOSED_WORD_MAX_CHARS: usize = 4;

/// 能拿来联想的词：都是字母、数字、汉字（没有标点、符号、`</s>` 这类记号），不是单个英文字母。
/// 有字级神经语言模型时，联想先从词级模型取这么多个后续词（差不多是前一个词的全部后续词），
/// 按字级模型给第一个字的概率留下 [`ASSOCIATE_RESCORE`] 个，再算整词的概率排出一页。
const ASSOCIATE_POOL: usize = 2000;
/// 见 [`ASSOCIATE_POOL`]：整词的概率每个要算一两步前向（约 1 ms 一步），留得太多上屏时会卡。
const ASSOCIATE_RESCORE: usize = 12;
/// 字级模型认为「下一个字是这个词的第一个字」的 log 概率低于这个（约 1/400）就不拿来联想（学到的搭配不受限）。
const ASSOCIATE_MIN_LOGPROB: f64 = -6.0;

fn associable(word: &str) -> bool {
    let n = word.chars().count();
    n > 0 && word.chars().all(char::is_alphanumeric) && !(n == 1 && word.is_ascii())
}

/// 热度够不够收词：一会儿工夫连着选三次，热度会因为这几毫秒的衰减差一点点到 3，不能因此不收。
fn reached(heat: f64, threshold: f64) -> bool {
    heat + 0.01 >= threshold
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            beam: BeamConfig::default(),
            max_candidates: 10,
            jianpin_fallback: true,
            fuzzy: false,
            fuzzy_groups: crate::syllable::fuzzy::DEFAULT,
            fuzzy_penalty: 1.0,
            fuzzy_fallback: true,
            shuangpin: false,
            shuangpin_scheme: crate::shuangpin::Scheme::Ziranma,
            shuangpin_abbrev: true,
            english_candidate: true,
            traditional: false,
            auto_learn: true,
            auto_learn_threshold: 3,
            typo_correction: true,
            history_weight: 1.0,
            completion: true,
            prefix_candidates: 16,
            more_candidates: true,
            nnlm_rerank: 8,
            nnlm_end_weight: 1.0,
        }
    }
}

/// 用户历史里的一条记录。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HistoryEntry {
    /// 热度：上次使用时的次数，已经按半衰期衰减过，可以带小数。到某个时刻的热度用 [`learn::decayed`] 算。
    pub count: f64,
    /// 上次使用时间（epoch 毫秒）。
    pub last_used_ms: u64,
}

/// 当前时间（epoch 毫秒）。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 候选里的一个词：词库里的写法和它的拼音（选词时学搭配用）。
#[derive(Clone, Debug)]
struct PickedWord {
    text: String,
    pinyin: String,
}

fn joined_text(words: &[PickedWord]) -> String {
    words.iter().map(|w| w.text.as_str()).collect()
}

/// 拼音引擎。
pub struct Engine {
    /// 排序所用模型、设置或学习数据的变更次数。用户词库另记版本。
    ranking_revision: std::sync::atomic::AtomicUsize,
    /// 原始词库（只读）。
    base_lexicon: Arc<dyn Lexicon>,
    /// 基础词库 + 用户词的合并视图，束搜索实际用它。
    lexicon: Arc<UserLexicon>,
    /// 实际用的词级语言模型：通用模型，或者混上了领域模型（[`Engine::set_domain_lm`]）。
    lm: Arc<dyn LanguageModel>,
    /// 通用模型本身：换掉、去掉领域模型时从它重新混。
    general_lm: Arc<dyn LanguageModel>,
    ranker: Arc<dyn Ranker>,
    /// 自定义排序器可以在共享引用下更新，无法用引擎版本判断前缀候选是否还有效。
    custom_ranker: bool,
    config: EngineConfig,
    /// 用户选词历史：候选文本 -> (次数, 上次时间)。
    history: RwLock<HashMap<String, HistoryEntry>>,
    /// 光标前已上屏的文本，用于上下文 bigram 特征。
    context: RwLock<String>,
    /// 用户学到的词搭配（上一个词 -> 这个词）。
    pairs: RwLock<UserPairs>,
    /// 最近一次选的词的最后一个词；光标前的文本以它结尾时，下一个词和它组成搭配。
    last_word: RwLock<String>,
    /// 上一次 input() 给出的候选：文本 -> 分词，选词时用它知道整句是哪几个词、各是怎么打的。
    /// 分词是词库里的写法；开着繁体时显示的文本和转换前的文本都能查到。
    last_words: RwLock<HashMap<String, Vec<PickedWord>>>,
    /// 词的读音表：学到的东西按读音分开记，见 [`learn::entry_for_reading`]。
    readings: readings::Readings,
    /// 简繁字符映射表。
    converter: RwLock<Arc<Converter>>,
    /// 英文词表：小写编码 -> 上屏形式（github -> GitHub）。
    english: RwLock<Arc<HashMap<String, String>>>,
    /// 字级神经语言模型（微信输入法的 nlrgpt2，本机有才加载），给整句候选重排。
    nnlm: RwLock<Option<Arc<nnlm::Nnlm>>>,
    /// 五笔码表（选了五笔才载入，见 [`Engine::load_wubi`]）。
    wubi: RwLock<Option<Arc<wubi::WubiTable>>>,
    /// 候选新词：分几次选出来拼成、第一次出现的词，第二次再拼出来才收进用户词库。
    new_words: RwLock<HashMap<String, learn::NewWord>>,
    /// 忘掉的词和忘掉的时间（[`Engine::forget_word`]），跟输入习惯一起存，几个进程合并时用，见 [`learn::FORGOTTEN_TTL_MS`]。
    forgotten: RwLock<learn::Forgotten>,
    /// 用户从候选框里选过、收下的英文原串（`Verah`）：小写键 -> 写法与热度。
    user_english: RwLock<HashMap<String, learn::EnglishWord>>,
    /// 最近的学习改动（[`Engine::undo_learning`] 用）。
    journal: Mutex<learn::Journal>,
    /// 后台存盘（[`Engine::save_user_dict_async`]）。引擎释放时先写完。
    saver: saver::Saver,
}

impl Engine {
    pub fn new(lexicon: Arc<dyn Lexicon>, lm: Arc<dyn LanguageModel>) -> Self {
        let merged = Arc::new(UserLexicon::new(lexicon.clone()));
        Self {
            readings: readings::Readings::new(lexicon.clone()),
            ranking_revision: std::sync::atomic::AtomicUsize::new(0),
            base_lexicon: lexicon,
            lexicon: merged,
            general_lm: lm.clone(),
            lm,
            ranker: Arc::new(LinearRanker::default()),
            custom_ranker: false,
            config: EngineConfig::default(),
            history: RwLock::new(HashMap::new()),
            context: RwLock::new(String::new()),
            pairs: RwLock::new(UserPairs::default()),
            last_word: RwLock::new(String::new()),
            last_words: RwLock::new(HashMap::new()),
            converter: RwLock::new(Arc::new(Converter::new())),
            english: RwLock::new(Arc::new(HashMap::new())),
            nnlm: RwLock::new(None),
            wubi: RwLock::new(None),
            new_words: RwLock::new(HashMap::new()),
            forgotten: RwLock::new(HashMap::new()),
            user_english: RwLock::new(HashMap::new()),
            journal: Mutex::new(learn::Journal::default()),
            saver: saver::Saver::default(),
        }
    }

    /// 加载微信输入法的字级神经语言模型（`nlrgpt2_nnlm.bin`），返回字表大小。
    /// 模型不随 WowType 分发，见 `docs/DATA.md`。
    pub fn load_nnlm<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let model = nnlm::Nnlm::load(path)?;
        let size = model.vocab_size();
        self.set_nnlm(Some(Arc::new(model)));
        Ok(size)
    }

    pub fn set_nnlm(&self, model: Option<Arc<nnlm::Nnlm>>) {
        if let Ok(mut slot) = self.nnlm.write() {
            *slot = model;
            self.ranking_changed();
        }
    }

    /// 混上一个领域词级模型（用户拿自己的语料用 `wowtype-lmbuild` 训的），None 去掉。
    /// 再设一次是换掉上一个，不会一层层叠着混。权重是 [`lm::DOMAIN_LM_WEIGHT`]。
    pub fn set_domain_lm(&mut self, model: Option<Arc<dyn LanguageModel>>) {
        self.lm = match model {
            Some(domain) => Arc::new(lm::MixedLm::new(
                self.general_lm.clone(),
                domain,
                lm::DOMAIN_LM_WEIGHT,
            )),
            None => self.general_lm.clone(),
        };
        self.ranking_changed();
    }

    pub fn has_nnlm(&self) -> bool {
        self.nnlm.read().map(|m| m.is_some()).unwrap_or(false)
    }

    /// 设置光标前的文本（上一次上屏的内容）。
    pub fn set_context(&self, text: &str) {
        if let Ok(mut slot) = self.context.write() {
            slot.clear();
            slot.push_str(text);
        }
    }

    pub fn context(&self) -> String {
        self.context.read().map(|s| s.clone()).unwrap_or_default()
    }

    /// 记录一次选词，用于历史特征。时间戳取当前时间。
    pub fn record_selection(&self, word: &str) {
        self.record_selection_at(word, now_ms());
    }

    /// 记录选词；当同一个词选够次数后自动加入用户词库。
    ///
    /// pinyin 是这次上屏时输入的拼音（用于生成用户词条）。词库里已有的词也会被
    /// 加成用户词——这等价于「记住用户的偏好」，不会覆盖原词条。
    /// 「选够次数」看的是衰减后的热度（[`learn::decayed`]），很久以前零零散散选过几次的不算。
    /// 是候选新词（[`Engine::record_composed_word`] 第一次拼出来的）时，这是第二次用，也收进去。
    pub fn record_selection_with_pinyin(&self, word: &str, pinyin: Option<&str>) {
        self.record_selection_with_pinyin_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_selection_with_pinyin`]。
    pub fn record_selection_with_pinyin_at(&self, word: &str, pinyin: Option<&str>, at_ms: u64) {
        self.record_selection_reading(word, pinyin, at_ms, true);
    }

    pub(crate) fn record_candidate_selection(&self, word: &str, pinyin: &str) {
        self.record_selection_reading(word, Some(pinyin), now_ms(), false);
    }

    fn record_selection_reading(
        &self,
        word: &str,
        pinyin: Option<&str>,
        at_ms: u64,
        legacy_shuangpin: bool,
    ) {
        let word = &self.lexicon_form(word);
        // 旧前端可能传双拼键串（如 vsgo）。会话传的候选读音已是全拼，xian 不能再解成 xi an。
        let decoded;
        let pinyin = match pinyin.filter(|p| !p.trim().is_empty()) {
            Some(keys) if legacy_shuangpin && self.config.shuangpin && !keys.trim().contains(' ') => {
                decoded = crate::shuangpin::to_full_pinyin(self.config.shuangpin_scheme, keys.trim());
                Some(decoded.as_str())
            }
            pinyin => pinyin,
        };
        let heat = self.record_pick(word, pinyin, at_ms);
        if !self.config.auto_learn || word.is_empty() {
            return;
        }
        let Some(pinyin) = pinyin else {
            return;
        };
        let threshold = f64::from(self.config.auto_learn_threshold.max(1));
        if reached(heat, threshold) {
            self.add_learned_word(word, pinyin, heat);
        } else if self.take_new_word(word, at_ms) {
            self.add_learned_word(word, pinyin, heat.max(threshold));
        }
    }

    /// 学到的词收进用户词库。heat 是选用热度，决定频次。
    fn add_learned_word(&self, word: &str, pinyin: &str, heat: f64) {
        if pinyin.trim().is_empty() {
            return;
        }
        // 频次随选用次数增长但有上限，避免用户词压过通用高频词
        let freq = (1000.0 * heat.round().max(1.0)).min(50_000.0);
        // 有几种读音的词，词库里这种读音本来就不比它少见：收了也不会更靠前。用户词库一个词只记一种读音，
        // 「还」一会儿 hai 一会儿 huan 的话，每上屏一次都要换读音、把用户词典从头建一遍
        if self.readings.lexicon_freq(word, pinyin).is_some_and(|f| f >= freq) {
            return;
        }
        let before = self.lexicon.entry(word);
        if self.lexicon.add(pinyin, word, freq).is_ok() {
            self.journal(vec![learn::Change::UserWord {
                word: word.to_string(),
                before,
                after: self.lexicon.entry(word),
            }]);
        }
    }

    /// 用户分几次选出来、拼成的一个词（最多 [`COMPOSED_WORD_MAX_CHARS`] 个字）（「霜」「频」「阁」→ 霜频阁）：
    /// 记一次选词；第一次只记成「候选新词」，[`learn::NEW_WORD_TTL_MS`]（30 天）里再用一次（再这样拼出来，
    /// 或者直接选了它）才收进用户词库，不用等选够 [`EngineConfig::auto_learn_threshold`] 次。
    ///
    /// 用户特意一段一段挑出来的，多半就是想要这个词；可一次就收的话，挑错一个字（「你好事竣」）
    /// 也成了用户词，所以要第二次确认。一次就打出来的整句不走这里，还是按次数学。
    /// 反馈见 https://x.com/so1v3/status/2120415675969896729
    pub fn record_composed_word(&self, word: &str, pinyin: &str) {
        self.record_composed_word_at(word, pinyin, now_ms());
    }

    /// 带时间戳的 [`Engine::record_composed_word`]。
    pub fn record_composed_word_at(&self, word: &str, pinyin: &str, at_ms: u64) {
        let word = &self.lexicon_form(word);
        // 超过四个字的多半是先选句首词、再选剩下的长句，不是要造的词：照常按次数学
        if word.chars().count() > COMPOSED_WORD_MAX_CHARS {
            self.record_selection_reading(word, Some(pinyin), at_ms, false);
            return;
        }
        let heat = self.record_pick(word, Some(pinyin), at_ms);
        if !self.config.auto_learn || word.is_empty() || pinyin.trim().is_empty() {
            return;
        }
        // 收的时候至少给到「选够次数」那一档的频次，下次一打就排前面
        let threshold = f64::from(self.config.auto_learn_threshold.max(1));
        if self.lexicon.entry(word).is_some()
            || reached(heat, threshold)
            || self.take_new_word(word, at_ms)
        {
            self.add_learned_word(word, pinyin, heat.max(threshold));
            return;
        }
        let Ok(mut new_words) = self.new_words.write() else {
            return;
        };
        let before = new_words.get(word.as_str()).cloned();
        let after = learn::NewWord {
            pinyin: pinyin.trim().to_string(),
            at_ms,
        };
        new_words.insert(word.clone(), after.clone());
        drop(new_words);
        self.journal(vec![learn::Change::NewWord {
            word: word.clone(),
            before,
            after: Some(after),
        }]);
    }

    /// word 是候选新词：从候选新词里拿掉（第二次用了，要么收进用户词库，要么过期了重新算），
    /// 没过期时返回 true。
    fn take_new_word(&self, word: &str, at_ms: u64) -> bool {
        let Ok(mut new_words) = self.new_words.write() else {
            return false;
        };
        let Some(seen) = new_words.remove(word) else {
            return false;
        };
        drop(new_words);
        let fresh = at_ms.saturating_sub(seen.at_ms) <= learn::NEW_WORD_TTL_MS;
        self.journal(vec![learn::Change::NewWord {
            word: word.to_string(),
            before: Some(seen),
            after: None,
        }]);
        fresh
    }

    /// 是不是还在等第二次的候选新词。
    pub fn is_new_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        self.new_words.read().is_ok_and(|n| n.contains_key(&word))
    }

    /// 从候选框里选了英文原串（`Verah`）：记一次选用，选够
    /// [`EngineConfig::auto_learn_threshold`] 次就收下，以后打 `verah` 能还原成 `Verah`
    /// 并排到首选（见 [`Engine::learned_english`]）。
    ///
    /// 只认纯 ASCII 字母、长度 2~32 的串。回车上屏的原始字母串不走这里（[`crate::session`]
    /// 只在上屏时传空拼音），终端里中文模式下打的密码不会因此进 history.tsv。
    /// 返回这次以后的热度；不是英文原串或关掉了自动学习时是 0。
    pub fn record_english_selection(&self, word: &str) -> f64 {
        self.record_english_selection_at(word, now_ms())
    }

    /// 带时间戳的 [`Engine::record_english_selection`]。
    pub fn record_english_selection_at(&self, word: &str, at_ms: u64) -> f64 {
        let Some(key) = learn::english_word_key(word) else {
            return 0.0;
        };
        if !self.config.auto_learn {
            return 0.0;
        }
        let Ok(mut english) = self.user_english.write() else {
            return 0.0;
        };
        let before = english.get(&key).cloned();
        let entry = learn::bumped(before.as_ref().map(|w| w.entry), at_ms);
        let heat = entry.count;
        // 收下以后一直算数：热度衰减到门槛以下也不收回，和用户词库里的词一样
        let learned = before.as_ref().is_some_and(|w| w.learned)
            || reached(heat, f64::from(self.config.auto_learn_threshold.max(1)));
        let after = learn::EnglishWord {
            text: word.to_string(),
            entry,
            learned,
        };
        english.insert(key.clone(), after.clone());
        drop(english);
        self.journal(vec![learn::Change::EnglishWord {
            key,
            before,
            after: Some(after),
        }]);
        heat
    }

    /// 用户从候选框里选过、已经收下的英文原串的写法（没学过或还没选够是 None）。
    pub fn learned_english(&self, input: &str) -> Option<String> {
        let key = learn::english_word_key(input)?;
        self.user_english
            .read()
            .ok()?
            .get(&key)
            .filter(|w| w.learned)
            .map(|w| w.text.clone())
    }

    /// 带时间戳的选词记录（方便测试），返回这次以后的热度。
    pub fn record_selection_at(&self, word: &str, at_ms: u64) -> f64 {
        self.record_pick(word, None, at_ms)
    }

    /// 记一次选词，返回这次以后这个词**按这种读音**的热度（[`learn::entry_for_reading`]）。
    ///
    /// 记两样：这个词的热度，和它跟前后词的搭配（见 [`learn`]），都分读音。`pinyin` 是怎么打的，
    /// 不知道时看上一次 input() 的候选。改了什么记进学习日志，[`Engine::undo_learning`] 能退回去。
    fn record_pick(&self, word: &str, pinyin: Option<&str>, at_ms: u64) -> f64 {
        if word.is_empty() {
            return 0.0;
        }
        let word = &self.lexicon_form(word);
        // 这个候选是哪几个词拼的（整句「我发给你」= 我 | 发给 | 你）
        let words: Vec<PickedWord> = self
            .last_words
            .read()
            .ok()
            .and_then(|m| m.get(word).cloned())
            .filter(|w| !w.is_empty())
            .unwrap_or_else(|| {
                vec![PickedWord {
                    text: word.to_string(),
                    pinyin: pinyin.unwrap_or_default().to_string(),
                }]
            });
        let typed = pinyin.map(str::to_string).unwrap_or_else(|| {
            words.iter().map(|w| w.pinyin.as_str()).collect::<Vec<_>>().join(" ")
        });
        let reading = self.readings.of(word, &typed);
        let mut changes = Vec::new();
        let mut heat = 0.0;
        if let Ok(mut history) = self.history.write() {
            // 词本身的那条是总数，不是最常用的读音另外再记一条
            let keys = std::iter::once(word.to_string())
                .chain(reading.other.iter().map(|other| learn::reading_key(word, other)));
            for key in keys {
                // 先按时间衰减再加 1：很久以前用得多的词不会一直顶着
                let before = history.get(&key).copied();
                let after = learn::bumped(before, at_ms);
                history.insert(key.clone(), after);
                changes.push(learn::Change::Word {
                    word: key,
                    before,
                    after: Some(after),
                });
            }
            heat = learn::entry_for_reading(&history, word, &reading).map_or(0.0, |e| e.count);
        }
        let start = self.start_word();
        if let Ok(mut pairs) = self.pairs.write() {
            let mut learn = |prev: &str, cur: &PickedWord| {
                let reading = self.readings.of(&cur.text, &cur.pinyin);
                changes.extend(pairs.learn_reading(prev, &cur.text, &reading, at_ms));
            };
            if let Some(prev) = &start {
                learn(prev, &words[0]);
            }
            for pair in words.windows(2) {
                learn(&pair[0].text, &pair[1]);
            }
        }
        if let (Ok(mut last), Some(tail)) = (self.last_word.write(), words.last()) {
            if *last != tail.text {
                changes.push(learn::Change::LastWord {
                    before: std::mem::replace(&mut *last, tail.text.clone()),
                    after: tail.text.clone(),
                });
            }
        }
        self.journal(changes);
        heat
    }

    fn journal(&self, changes: Vec<learn::Change>) {
        if !changes.is_empty() {
            self.ranking_changed();
        }
        if let Ok(mut journal) = self.journal.lock() {
            for change in changes {
                journal.push(change);
            }
        }
    }

    /// 学习日志的位置：学习前后各取一次，[`Engine::undo_learning`] 拿这两个数退回中间学到的。
    pub fn learn_mark(&self) -> u64 {
        self.journal.lock().map(|j| j.mark()).unwrap_or(0)
    }

    /// 撤销 [start, end)（[`Engine::learn_mark`] 取的）之间学到的东西：选词热度、搭配、自动收进用户词库的词、
    /// 候选新词都回到学之前。只改回后来没再被改过的（别的输入框接着学了同一个词，那份不动）。
    /// 不重算：学的时候记下了改之前的值。start 已经挤出日志（隔了上千条改动）时什么也不做。
    /// 返回是不是真的退了什么。
    pub fn undo_learning(&self, start: u64, end: u64) -> bool {
        let Some(changes) = self.journal.lock().ok().and_then(|mut j| j.take(start, end)) else {
            return false;
        };
        let mut undone = false;
        for change in changes {
            undone |= self.revert(change);
        }
        if undone {
            self.ranking_changed();
        }
        undone
    }

    /// 把一条改动改回去（现在的值还是那次改成的才改）。
    fn revert(&self, change: learn::Change) -> bool {
        match change {
            learn::Change::Word { word, before, after } => {
                let Ok(mut history) = self.history.write() else {
                    return false;
                };
                if history.get(&word).copied() != after {
                    return false;
                }
                match before {
                    Some(entry) => history.insert(word, entry),
                    None => history.remove(&word),
                };
            }
            learn::Change::Pair {
                prev,
                cur,
                before,
                after,
            } => {
                let Ok(mut pairs) = self.pairs.write() else {
                    return false;
                };
                if pairs.get(&prev, &cur) != after {
                    return false;
                }
                pairs.set(&prev, &cur, before);
            }
            learn::Change::LastWord { before, after } => {
                let Ok(mut last) = self.last_word.write() else {
                    return false;
                };
                if *last != after {
                    return false;
                }
                *last = before;
            }
            learn::Change::UserWord { word, before, after } => {
                if self.lexicon.entry(&word) != after {
                    return false;
                }
                match before {
                    Some((pinyin, freq)) => {
                        let _ = self.lexicon.add(&pinyin, &word, freq);
                    }
                    None => {
                        self.lexicon.remove(&word);
                    }
                }
            }
            learn::Change::NewWord { word, before, after } => {
                let Ok(mut new_words) = self.new_words.write() else {
                    return false;
                };
                if new_words.get(&word) != after.as_ref() {
                    return false;
                }
                match before {
                    Some(seen) => new_words.insert(word, seen),
                    None => new_words.remove(&word),
                };
            }
            learn::Change::EnglishWord { key, before, after } => {
                let Ok(mut english) = self.user_english.write() else {
                    return false;
                };
                if english.get(&key) != after.as_ref() {
                    return false;
                }
                match before {
                    Some(word) => english.insert(key, word),
                    None => english.remove(&key),
                };
            }
        }
        true
    }

    /// 光标前的最后一个词：上一次选的词，而且光标前的文本正好以它结尾
    /// （中间换了输入框、删了字，就不算）。
    fn start_word(&self) -> Option<String> {
        let last = self.last_word.read().ok()?.clone();
        if last.is_empty() {
            return None;
        }
        // 记的是词库里的写法，光标前是上屏的（开着繁体就是转换过的）字
        let shown = self.shown_text(&last);
        let context = self.context.read().ok()?;
        context.trim_end().ends_with(&shown).then_some(last)
    }

    /// 候选显示的字在词库里怎么写。开着繁体时候选是转换过的，学词、记热度和搭配、
    /// 忘词都得用转换前的写法：词库、热度、搭配都按它查，关掉繁体后学过的词也照样能用。
    /// 不是上一次 input() 的候选就原样返回。
    pub fn lexicon_form(&self, shown: &str) -> String {
        if self.config.traditional {
            if let Some(words) = self.last_words.read().ok().and_then(|m| m.get(shown).cloned()) {
                if !words.is_empty() {
                    return joined_text(&words);
                }
            }
        }
        shown.to_string()
    }

    /// 词库里的写法在候选里显示成什么：开着繁体就转一次。
    pub(crate) fn shown_text(&self, text: &str) -> String {
        match self.converter.read() {
            Ok(conv) if self.config.traditional && !conv.is_empty() => conv.convert(text),
            _ => text.to_string(),
        }
    }

    /// 学到的搭配数。
    pub fn pair_count(&self) -> usize {
        self.pairs.read().map(|p| p.len()).unwrap_or(0)
    }

    /// 把用户输入习惯（词的热度、词搭配、候选新词、用户英文原串）存到 TSV。
    /// 热度已经衰减得几乎没有的不写。在调用的线程上写完才返回（要等 fsync）；
    /// 按键的线程上用 [`Engine::save_history_async`]。
    pub fn save_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        // 后台还排着、正在写的旧数据先写完，别等这次写好以后再盖上去
        self.saver.flush();
        let (history, pairs, new_words, forgotten, english) = self.history_snapshot()?;
        let text =
            crate::learn::history_text_with(&history, &pairs, &new_words, &forgotten, &english, now_ms());
        crate::fsutil::write_atomic(path.as_ref(), text.as_bytes())
    }

    /// 在后台存输入习惯：这里只在锁里抄一份，排成文字、写文件（两次 fsync）在存盘的线程上做。
    /// 连着几次还没写的合并成一次。[`Engine::save_wait`] 等写完。
    pub fn save_history_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let (history, pairs, new_words, forgotten, english) = self.history_snapshot()?;
        let now = now_ms();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || {
                Ok(crate::learn::history_text_with(
                    &history, &pairs, &new_words, &forgotten, &english, now,
                ))
            }),
        );
        Ok(())
    }

    /// 在后台存用户词库，见 [`Engine::save_history_async`]。
    pub fn save_user_dict_async<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        let words = self.lexicon.words();
        self.saver.submit(
            path.as_ref().to_path_buf(),
            Box::new(move || Ok(crate::lexicon::user_dict_text(&words))),
        );
        Ok(())
    }

    /// 等后台存盘写完：timeout 是 None 时一直等（进程退出、换词库前），Some(0) 只看一眼。
    /// 写失败的原因只报一次。引擎释放时也会等写完。
    pub fn save_wait(&self, timeout: Option<std::time::Duration>) -> saver::SaveStatus {
        self.saver.wait(timeout)
    }

    /// 输入习惯的一份拷贝（在锁里抄，存盘用）。
    #[allow(clippy::type_complexity)]
    fn history_snapshot(
        &self,
    ) -> Result<(
        HashMap<String, HistoryEntry>,
        UserPairs,
        HashMap<String, learn::NewWord>,
        learn::Forgotten,
        HashMap<String, learn::EnglishWord>,
    )> {
        let history = self
            .history
            .read()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?
            .clone();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?
            .clone();
        let new_words = self
            .new_words
            .read()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?
            .clone();
        let forgotten = self
            .forgotten
            .read()
            .map_err(|_| anyhow::anyhow!("forgotten lock poisoned"))?
            .clone();
        let english = self
            .user_english
            .read()
            .map_err(|_| anyhow::anyhow!("english lock poisoned"))?
            .clone();
        Ok((history, pairs, new_words, forgotten, english))
    }

    /// 读回 [`Engine::save_history`] 存的输入习惯，返回条数。
    pub fn load_history<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let mut history = self
            .history
            .write()
            .map_err(|_| anyhow::anyhow!("history lock poisoned"))?;
        let mut pairs = self
            .pairs
            .write()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        let mut new_words = self
            .new_words
            .write()
            .map_err(|_| anyhow::anyhow!("new words lock poisoned"))?;
        let mut forgotten = self
            .forgotten
            .write()
            .map_err(|_| anyhow::anyhow!("forgotten lock poisoned"))?;
        let mut english = self
            .user_english
            .write()
            .map_err(|_| anyhow::anyhow!("english lock poisoned"))?;
        let n = crate::learn::load_history_with(
            path,
            &mut history,
            &mut pairs,
            &mut new_words,
            &mut forgotten,
            &mut english,
        )?;
        drop((history, pairs, new_words, forgotten, english));
        self.ranking_changed();
        // 别的进程忘掉的词：用户词库里的也去掉（用户词库没有时间，按忘掉的记录来）
        self.drop_forgotten_user_words();
        Ok(n)
    }

    /// 上次选这个词时的次数（衰减过、四舍五入），没选过是 0。
    pub fn history_count(&self, word: &str) -> u32 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| e.count.round() as u32))
            .unwrap_or(0)
    }

    /// 这个词 at_ms 时的选词热度（衰减到那时），没选过是 0。
    pub fn history_heat(&self, word: &str, at_ms: u64) -> f64 {
        self.history
            .read()
            .ok()
            .and_then(|h| h.get(word).map(|e| learn::decayed(*e, at_ms)))
            .unwrap_or(0.0)
    }

    pub fn with_config(mut self, config: EngineConfig) -> Self {
        self.config = config;
        self
    }

    pub fn with_ranker(mut self, ranker: Arc<dyn Ranker>) -> Self {
        self.ranker = ranker;
        self.custom_ranker = true;
        self
    }

    pub fn set_beam_size(&mut self, beam_size: usize) {
        self.config.beam.beam_size = beam_size.max(1);
        self.ranking_changed();
    }

    /// 开关模糊音。
    pub fn set_fuzzy(&mut self, on: bool) {
        self.config.fuzzy = on;
        self.ranking_changed();
    }

    /// 把模糊音索引、单字的读音表先建好（从快照载入的已经带着）。模糊音打开或者兜底（默认开）都要用；
    /// 不先建的话，第一次碰到要查模糊音的输入时现建，会卡一下（55 万条约 0.2 秒）。载入词库的后台线程里调。
    pub fn prepare_fuzzy(&self) {
        self.base_lexicon.prepare_fuzzy();
    }

    /// 模糊音关着时的兜底（见 [`EngineConfig::fuzzy_fallback`]），默认开。
    pub fn set_fuzzy_fallback(&mut self, on: bool) {
        self.config.fuzzy_fallback = on;
        self.ranking_changed();
    }

    /// 设置打开的模糊音分组（`syllable::fuzzy::*` 位掩码）。不用重建索引。
    pub fn set_fuzzy_groups(&mut self, groups: u32) {
        self.config.fuzzy_groups = groups & crate::syllable::fuzzy::ALL;
        self.ranking_changed();
    }

    pub fn set_typo_correction(&mut self, on: bool) {
        self.config.typo_correction = on;
        self.ranking_changed();
    }

    /// 用户习惯权重（见 [`EngineConfig::history_weight`]），0.0–10.0。
    pub fn set_history_weight(&mut self, weight: f32) {
        self.config.history_weight = if weight.is_finite() {
            weight.clamp(0.0, 10.0)
        } else {
            1.0
        };
        self.ranking_changed();
    }

    /// 最后一个音节的补全（见 [`EngineConfig::completion`]），默认开。
    pub fn set_completion(&mut self, on: bool) {
        self.config.completion = on;
        self.ranking_changed();
    }

    /// 全拼走不通时是否试简拼（见 [`EngineConfig::jianpin_fallback`]），默认开。
    pub fn set_jianpin_fallback(&mut self, on: bool) {
        self.config.jianpin_fallback = on;
        self.ranking_changed();
    }

    /// 是否也出 CJK 扩展 B 区及以后的单字（默认不出，常见字体显示不了；通用规范汉字表里的照常）。
    pub fn set_rare_ext_chars(&mut self, on: bool) {
        self.config.beam.rare_ext_chars = on;
        self.ranking_changed();
    }

    /// 开关双拼。
    pub fn set_shuangpin(&mut self, on: bool) {
        self.config.shuangpin = on;
        self.ranking_changed();
    }

    /// 选双拼方案（不改开关）。
    pub fn set_shuangpin_scheme(&mut self, scheme: crate::shuangpin::Scheme) {
        self.config.shuangpin_scheme = scheme;
        self.ranking_changed();
    }

    /// 双拼的简拼开关（见 [`EngineConfig::shuangpin_abbrev`]）。
    pub fn set_shuangpin_abbrev(&mut self, on: bool) {
        self.config.shuangpin_abbrev = on;
        self.ranking_changed();
    }

    /// 双拼的简拼读法（每个键当一个声母）；开关关着、不全是声母时 None。
    fn shuangpin_abbrev_reading(&self, input: &str) -> Option<crate::shuangpin::Decoded> {
        (self.config.shuangpin_abbrev && self.config.jianpin_fallback)
            .then(|| crate::shuangpin::abbrev(self.config.shuangpin_scheme, input))
            .flatten()
    }

    /// 编辑区里怎么显示还没选的输入：双拼翻成全拼（`vsgo` -> `zhong'guo`），全拼返回 None。
    /// 按双拼读不通、只能当简拼时显示简拼（`sm` -> `s'm`）。
    pub fn shuangpin_display(&self, input: &str) -> Option<String> {
        if !self.config.shuangpin {
            return None;
        }
        let scheme = self.config.shuangpin_scheme;
        let decoded_empty = if self.config.fuzzy {
            crate::shuangpin::decode_fuzzy(scheme, input, self.config.fuzzy_groups).is_empty()
        } else {
            crate::shuangpin::decode(scheme, input).is_empty()
        };
        if decoded_empty {
            if let Some(abbrev) = self.shuangpin_abbrev_reading(input) {
                return Some(abbrev.pinyin);
            }
        }
        if self.config.fuzzy {
            Some(crate::shuangpin::display_fuzzy(
                scheme,
                input,
                self.config.fuzzy_groups,
            ))
        } else {
            Some(crate::shuangpin::display(scheme, input))
        }
    }

    /// 开关繁体输出。
    pub fn set_traditional(&mut self, on: bool) {
        self.config.traditional = on;
        self.ranking_changed();
    }

    /// 载入简繁映射表，返回条目数。
    /// 载入英文词表，返回词条数。
    ///
    /// 每行一个词；也直接接受 rime 的 en.dict.yaml（「上屏<TAB>编码」，
    /// 注释和 YAML 头会被跳过）。只收 2~32 个字母的编码。
    pub fn load_english<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let text = std::fs::read_to_string(path)?;
        Ok(self.load_english_str(&text))
    }

    /// 从字符串载入英文词表（追加），返回累计词条数。
    pub fn load_english_str(&self, text: &str) -> usize {
        let mut map: HashMap<String, String> = self
            .english
            .read()
            .map(|m| m.as_ref().clone())
            .unwrap_or_default();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut cols = line.split('\t');
            let word = cols.next().unwrap_or("").trim();
            let code = cols.next().map(str::trim).unwrap_or(word);
            if code.len() < 2 || code.len() > 32 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
                continue;
            }
            if word.is_empty() || !word.eq_ignore_ascii_case(code) {
                // 缩写（January<TAB>Jan）只认上屏与编码一致的条目
                continue;
            }
            let key = code.to_ascii_lowercase();
            match map.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert(word.to_string());
                }
                Entry::Occupied(mut slot) => {
                    // 同一个词有大小写两种写法时，留全小写的（march 而不是 March）
                    if word.bytes().all(|b| !b.is_ascii_uppercase()) {
                        slot.insert(word.to_string());
                    }
                }
            }
        }
        let len = map.len();
        if let Ok(mut slot) = self.english.write() {
            *slot = Arc::new(map);
            self.ranking_changed();
        }
        len
    }

    pub fn english_len(&self) -> usize {
        self.english.read().map(|m| m.len()).unwrap_or(0)
    }

    /// 英文词表：小写 -> 上屏的写法。
    pub fn english_words(&self) -> Arc<HashMap<String, String>> {
        self.english.read().map(|m| m.clone()).unwrap_or_default()
    }

    pub fn load_conversion<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let conv = Converter::from_tsv_path(path)?;
        let len = conv.len();
        self.install_converter(conv);
        Ok(len)
    }

    /// 直接装载一张映射表（测试或程序内生成时用）。
    pub fn install_converter(&self, conv: Converter) {
        if let Ok(mut slot) = self.converter.write() {
            *slot = Arc::new(conv);
            self.ranking_changed();
        }
    }

    pub fn conversion_len(&self) -> usize {
        self.converter.read().map(|c| c.len()).unwrap_or(0)
    }

    /// 把候选转成繁体，并合并转换后重复的候选。分词不转，还是词库里的写法（学词用）。
    fn apply_traditional(&self, candidates: &mut Vec<Candidate>) {
        let conv = match self.converter.read() {
            Ok(slot) if !slot.is_empty() => slot.clone(),
            _ => return,
        };
        let mut best: HashMap<String, Candidate> = HashMap::new();
        for mut candidate in std::mem::take(candidates) {
            candidate.text = conv.convert(&candidate.text);
            match best.entry(candidate.text.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(candidate);
                }
                Entry::Occupied(mut slot) => {
                    if candidate.score > slot.get().score {
                        slot.insert(candidate);
                    }
                }
            }
        }
        let mut list: Vec<Candidate> = best.into_values().collect();
        list.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        list.truncate(self.config.max_candidates.max(1));
        *candidates = list;
    }

    /// 载入五笔码表（`wubi86.tsv`），替换上一次载入的，返回条数。
    pub fn load_wubi<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let table = wubi::WubiTable::load_tsv(path)?;
        let len = table.len();
        self.set_wubi(Some(Arc::new(table)));
        Ok(len)
    }

    /// 换五笔码表，None 卸掉。
    pub fn set_wubi(&self, table: Option<Arc<wubi::WubiTable>>) {
        if let Ok(mut slot) = self.wubi.write() {
            *slot = table;
            self.ranking_changed();
        }
    }

    /// 载入了的五笔码表。
    pub fn wubi(&self) -> Option<Arc<wubi::WubiTable>> {
        self.wubi.read().ok().and_then(|t| t.clone())
    }

    pub fn set_max_candidates(&mut self, max_candidates: usize) {
        self.config.max_candidates = max_candidates.max(1);
        self.ranking_changed();
    }

    pub fn lexicon(&self) -> &Arc<UserLexicon> {
        &self.lexicon
    }

    pub fn base_lexicon(&self) -> &Arc<dyn Lexicon> {
        &self.base_lexicon
    }

    /// 添加用户词（拼音可以是 ni hao / nihao / xi'an）。
    pub fn add_user_word(&self, pinyin: &str, word: &str, freq: f64) -> Result<()> {
        self.unforget(word);
        self.lexicon.add(pinyin, word, freq)
    }

    /// 特意加进来的词（设置里加、导入）不再算忘掉的。忘掉以后又选了的不用这个：热度的时间比忘掉的晚，
    /// 合并、存盘时按时间就知道又要了（选了又退格撤销的话热度退回去，还算忘掉的）。
    fn unforget(&self, word: &str) {
        let known = self.forgotten.read().is_ok_and(|f| f.contains_key(word));
        if known {
            if let Ok(mut forgotten) = self.forgotten.write() {
                forgotten.remove(word);
            }
            // 现在只有 add_user_word 调它，接着加词时用户词库的版本也会变；单独调也要让缓存的候选作废
            self.ranking_changed();
        }
    }

    /// 按忘掉的词去掉用户词库里的（合并别的进程存的用户词库、输入习惯以后）。忘掉以后又选过的
    /// （热度的时间更晚）留着；自定义词不动。
    fn drop_forgotten_user_words(&self) {
        let words: Vec<String> = match (self.forgotten.read(), self.history.read()) {
            (Ok(f), Ok(history)) if !f.is_empty() => f
                .iter()
                .filter(|(w, at)| history.get(w.as_str()).map_or(true, |e| e.last_used_ms <= **at))
                .map(|(w, _)| w.clone())
                .collect(),
            _ => return,
        };
        for word in words {
            if !self.lexicon.is_custom(&word) {
                self.lexicon.remove(&word);
            }
        }
    }

    /// 是不是记着忘掉了（测试、诊断用）。
    pub fn is_forgotten(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        self.forgotten.read().is_ok_and(|f| f.contains_key(&word))
    }

    /// 删除用户词，返回是否删掉了。
    pub fn remove_user_word(&self, word: &str) -> bool {
        self.lexicon.remove(word)
    }

    /// 忘掉学过的一个词（候选框里 Ctrl+Delete）：用户词库里的这个词、它的选词热度、
    /// 和它有关的搭配都去掉。词库里本来就有的词删不掉，去掉学到的加分后回到原来的位置。
    /// 设置里加的自定义词不动。返回是否真的忘掉了什么。
    pub fn forget_word(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        let word = word.as_str();
        if word.is_empty() || self.lexicon.is_custom(word) {
            return false;
        }
        let mut forgot = self.lexicon.remove(word);
        if let Ok(mut history) = self.history.write() {
            forgot |= history.remove(word).is_some();
            // 按别的读音另记的（和(huo)）也去掉
            history.retain(|key, _| learn::base_word(key) != word);
        }
        if let Ok(mut new_words) = self.new_words.write() {
            forgot |= new_words.remove(word).is_some();
        }
        if let Some(key) = learn::english_word_key(word) {
            if let Ok(mut english) = self.user_english.write() {
                forgot |= english.remove(&key).is_some();
            }
        }
        if let Ok(mut pairs) = self.pairs.write() {
            forgot |= pairs.remove_word(word) > 0;
        }
        // 记下忘掉的时间（这个进程里本来没学过也记：别的应用进程可能学过，合并时按它去掉），跟输入习惯一起存
        if let Ok(mut forgotten) = self.forgotten.write() {
            forgotten.insert(word.to_string(), now_ms());
        }
        // 下一次上屏别再拿刚忘掉的词接搭配
        if let Ok(mut last) = self.last_word.write() {
            if *last == word {
                last.clear();
            }
        }
        self.ranking_changed();
        forgot
    }

    /// [`Engine::forget_word`] 会不会忘掉什么：word 学过（在用户词库里、有选词热度、是攒着的新词、
    /// 有它在前的搭配、是从候选框里选过的英文原串），又不是设置里加的自定义词。只看不改，候选框的右键菜单据此决定给不给「忘掉这个词」，
    /// 展开面板一屏 36 个都要问，所以每样只查一次表：它在后的搭配要扫一遍全部搭配，不看（选过它才有这种搭配，
    /// 那时也记了选词热度）。
    pub fn can_forget(&self, word: &str) -> bool {
        let word = self.lexicon_form(word);
        let word = word.as_str();
        if word.is_empty() || self.lexicon.is_custom(word) {
            return false;
        }
        self.lexicon.contains(word)
            || self.history.read().is_ok_and(|h| h.contains_key(word))
            || self.new_words.read().is_ok_and(|n| n.contains_key(word))
            || self.pairs.read().is_ok_and(|p| p.has_prev(word))
            || learn::english_word_key(word)
                .is_some_and(|key| self.user_english.read().is_ok_and(|e| e.contains_key(&key)))
    }

    pub fn user_words(&self) -> Vec<(String, String, f64)> {
        self.lexicon.words()
    }

    /// 存用户词库（在调用的线程上写完才返回）；按键的线程上用 [`Engine::save_user_dict_async`]。
    pub fn save_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<()> {
        self.saver.flush();
        self.lexicon.save_tsv(path)
    }

    /// 读用户词库，和内存里的合并（同一个词留大的频次）。记着忘掉了的词不合并回来（见 [`Engine::forget_word`]）。
    pub fn load_user_dict<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        let n = self.lexicon.load_tsv(path)?;
        self.drop_forgotten_user_words();
        Ok(n)
    }

    /// 读自定义词文件（custom.tsv），整体替换上一次读到的；文件不存在就清空。
    pub fn load_custom_words<P: AsRef<std::path::Path>>(&self, path: P) -> Result<usize> {
        self.lexicon.load_custom(path)
    }

    pub fn lm(&self) -> &Arc<dyn LanguageModel> {
        &self.lm
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    /// 基于上一词的候选预测（「预测词库」）：先是用户学到的搭配（prev 后面选过的，热的在前，
    /// 热度不到 [`learn::MIN_PICK_HEAT`] 的不算），再是词级语言模型里常跟在 prev 后面的词。
    ///
    /// 返回 (词, 分数)，按分数降序：模型的是对数概率（不大于 0），学到的搭配是 ln(1+热度)（大于 0，排在前面）。
    /// 都是词库里的写法。语言模型没接入预测能力、也没学过时返回空。
    pub fn predict_next(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = self
            .pairs
            .read()
            .map(|pairs| pairs.next_words(prev, now_ms()))
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
            .map(|(word, heat)| (word, heat.ln_1p()))
            .take(limit)
            .collect();
        for (word, score) in self.lm.top_next(prev, limit) {
            if out.len() >= limit {
                break;
            }
            if !out.iter().any(|(w, _)| *w == word) {
                out.push((word, score));
            }
        }
        out
    }

    /// 上屏以后的联想（会话用）：before 是光标前已上屏的字（末尾是刚上屏的 just），返回最多 limit 个
    /// 常跟在后面的词（词库里的写法）。
    ///
    /// 按上文末尾的词查 [`Engine::predict_next`]：先试最近一次选的词（光标前正好以它结尾），再试末尾 4、3、2、1 个字，
    /// 用第一个查得到的（短的字查出来的多半接不上，不拿来凑数）。去掉标点、符号、单个字母，和刚上屏的一样的。
    pub fn associate(&self, before: &str, just: &str, limit: usize) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        if let Ok(last) = self.last_word.read() {
            if !last.is_empty() && before.ends_with(&self.shown_text(&last)) {
                keys.push(last.clone());
            }
        }
        let chars: Vec<char> = before.chars().collect();
        for n in (1..=chars.len().min(4)).rev() {
            let tail: String = chars[chars.len() - n..].iter().collect();
            if !keys.contains(&tail) {
                keys.push(tail);
            }
        }
        let just_plain = self.lexicon_form(just);
        let nnlm = self.nnlm.read().ok().and_then(|m| m.clone());
        let learned: Vec<String> = self
            .pairs
            .read()
            .map(|p| p.next_words(keys.first().map_or("", String::as_str), now_ms()))
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, heat)| *heat >= learn::MIN_PICK_HEAT)
            .map(|(w, _)| w)
            .collect();
        for key in &keys {
            // 有字级模型时多取一些再按它重排（见 ASSOCIATE_POOL）
            let pool = if nnlm.is_some() { ASSOCIATE_POOL.max(limit) } else { limit.saturating_mul(2) };
            let mut out: Vec<(String, f64)> = Vec::new();
            for (word, score) in self.predict_next(key, pool) {
                if !associable(&word) || word == *key || word == just || word == just_plain {
                    continue;
                }
                if out.iter().any(|(w, _)| *w == word) {
                    continue;
                }
                out.push((word, score));
            }
            if let Some(model) = &nnlm {
                // 词级模型给的是 ln(P(词|前词) / P(词))，按它排偏向罕见的固定搭配（你好 -> 久放、谢谢 -> 抬爱）；
                // 字级模型给的是真正的条件概率：按「光标前的字接这个词的第一个字」重排，学到的搭配照旧在前
                // 先按第一个字的概率粗筛（一次前向，之后每个词只是一次点积），再给留下的算整词的概率
                let context = model.context_tokens(before);
                // 单独一个模型不认识的字：见 NNLM_UNKNOWN_CHAR
                let unknown = |w: &str| {
                    let mut chars = w.chars();
                    match (chars.next(), chars.next()) {
                        (Some(c), None) if !model.knows(c) => NNLM_UNKNOWN_CHAR,
                        _ => 0.0,
                    }
                };
                let mut scored: Vec<(String, f64, bool)> = out
                    .into_iter()
                    .map(|(w, _)| {
                        let first = w.chars().next().unwrap_or(' ');
                        let r = f64::from(model.next_char_logprob(&context, first)) + unknown(&w);
                        let mine = learned.contains(&w);
                        (w, r, mine)
                    })
                    .filter(|(_, r, mine)| *mine || *r >= ASSOCIATE_MIN_LOGPROB)
                    .collect();
                scored.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
                scored.truncate(ASSOCIATE_RESCORE);
                // 整词的 log 概率按字数的平方根折算：不全按总和（总偏向单字）也不全按平均（总偏向长词）
                let texts: Vec<&str> = scored.iter().map(|(w, _, _)| w.as_str()).collect();
                let whole = model.score_many(&context, &texts);
                for ((w, r, _), s) in scored.iter_mut().zip(whole) {
                    let n = w.chars().count().max(1) as f64;
                    *r = (s + unknown(w)) / n.sqrt();
                }
                scored.sort_by(|a, b| b.2.cmp(&a.2).then(b.1.total_cmp(&a.1)));
                out = scored.into_iter().map(|(w, r, _)| (w, r)).collect();
            }
            out.truncate(limit);
            if !out.is_empty() {
                return out.into_iter().map(|(w, _)| w).collect();
            }
        }
        Vec::new()
    }

    pub fn input(&self, raw: &str) -> Vec<Candidate> {
        self.input_at(raw, now_ms())
    }

    /// 带时间戳的输入：历史特征的时间衰减按 at_ms 计算，便于测试与回放。
    pub fn input_at(&self, raw: &str, at_ms: u64) -> Vec<Candidate> {
        self.try_input_at(raw, at_ms).unwrap_or_default()
    }

    /// 可返回错误的版本，供 CLI/FFI 使用。
    pub fn try_input(&self, raw: &str) -> Result<Vec<Candidate>> {
        self.try_input_at(raw, now_ms())
    }

    pub fn try_input_at(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let mut result = self.decode_input(raw, at_ms)?;
        self.remember_candidate_words(&result);
        // 自定义词里的 \n、\t 到这里才换成真的换行、制表符（词库是一行一条的 TSV）
        for c in &mut result {
            if c.text.contains('\\') {
                c.text = unescape_custom(&c.text);
            }
        }
        Ok(result)
    }

    /// 改了会影响候选排序的设置、模型、学到的东西都要调：会话退格时取回的是记下的候选（`PinyinHistory`），
    /// 候选版本（`candidate_revision`）没变就不重算。用户词库的增删由它自己的版本号记（`UserLexicon::revision`）。
    fn ranking_changed(&self) {
        self.ranking_revision.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn candidate_revision(&self) -> (usize, usize) {
        (
            self.ranking_revision.load(std::sync::atomic::Ordering::Acquire),
            self.lexicon.revision(),
        )
    }

    pub(crate) fn try_session_input<'a>(
        &self,
        raw: &str,
        context: &str,
        history: Option<&'a mut PinyinHistory>,
    ) -> Result<std::borrow::Cow<'a, [Candidate]>> {
        use std::borrow::Cow;

        self.set_context(context);
        let result = if let Some(history) = history {
            if !self.custom_ranker
                && self.base_lexicon.is_static()
                && !self.config.shuangpin
                && raw.len() <= 128
            {
                self.decode_with_history(raw, history, context)?
            } else {
                history.clear();
                Cow::Owned(self.decode_input(raw, now_ms())?)
            }
        } else {
            Cow::Owned(self.decode_input(raw, now_ms())?)
        };
        self.remember_candidate_words(&result);
        Ok(result)
    }

    fn decode_with_history<'a>(
        &self,
        raw: &str,
        history: &'a mut PinyinHistory,
        context: &str,
    ) -> Result<std::borrow::Cow<'a, [Candidate]>> {
        use std::borrow::Cow;

        let revision = self.candidate_revision();
        if history.revision != revision || history.context != context {
            history.clear();
            history.revision = revision;
            history.context.clear();
            history.context.push_str(context);
        }
        history
            .entries
            .retain(|(prefix, at, _)| raw.starts_with(prefix) && at.elapsed().as_secs() < 60);
        if !history.entries.back().is_some_and(|(prefix, _, _)| prefix == raw) {
            let result = self.decode_input(raw, now_ms())?;
            if result.len() > 1000 || self.candidate_revision() != revision {
                return Ok(Cow::Owned(result));
            }
            if history.entries.len() == 64 {
                history.entries.pop_front();
            }
            history
                .entries
                .push_back((raw.to_owned(), std::time::Instant::now(), result));
        }
        Ok(Cow::Borrowed(&history.entries.back().unwrap().2))
    }

    fn decode_input(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let mut result = if self.config.shuangpin {
            self.shuangpin_candidates(raw, at_ms)?
        } else {
            self.pinyin_candidates(raw, None, None, None, at_ms)?
        };
        self.prepend_custom_codes(raw, &mut result);
        Ok(result)
    }

    fn remember_candidate_words(&self, result: &[Candidate]) {
        if let Ok(mut last) = self.last_words.write() {
            last.clear();
            for c in result {
                if !is_raw_candidate(c) {
                    let words: Vec<PickedWord> = c
                        .words
                        .iter()
                        .map(|w| PickedWord {
                            text: w.text.clone(),
                            pinyin: w.pinyin.clone(),
                        })
                        .collect();
                    if self.config.traditional {
                        last.insert(joined_text(&words), words.clone());
                    }
                    last.insert(c.text.clone(), words);
                }
            }
        }
    }

    /// 输入正好是某个自定义编码（mail、wdyx）时，把对应的词放在最前面。
    fn prepend_custom_codes(&self, raw: &str, result: &mut Vec<Candidate>) {
        let words = self.lexicon.custom_code_words(raw.trim());
        if words.is_empty() {
            return;
        }
        result.retain(|c| !words.contains(&c.text));
        let front = words.into_iter().map(|text| Candidate {
            pinyin: String::new(),
            score: 0.0,
            features: Feature::default(),
            words: vec![CandidateWord {
                text: text.clone(),
                pinyin: String::new(),
                freq: crate::lexicon::CUSTOM_WORD_FREQ,
                known: true,
            }],
            consumed: raw.len(),
            text,
        });
        result.splice(0..0, front);
    }

    /// 双拼：按键对确定音节，用这些音节查词并和全拼共用排序流程，
    /// 最后把候选用掉的全拼字节数换回双拼键的字节数。
    fn shuangpin_candidates(&self, raw: &str, at_ms: u64) -> Result<Vec<Candidate>> {
        let display = raw.trim();
        let leading = raw.len() - raw.trim_start().len();
        let scheme = self.config.shuangpin_scheme;
        let variants = if self.config.fuzzy {
            crate::shuangpin::decode_fuzzy(scheme, display, self.config.fuzzy_groups)
        } else {
            crate::shuangpin::decode(scheme, display)
        };
        let abbrev = self.shuangpin_abbrev_reading(display);
        let Some(first) = variants.first() else {
            if let Some(abbrev) = &abbrev {
                // 按双拼读不通、每个键都是声母（sm）：当全拼的简拼 s'm 打，和全拼打 sm 一样
                let mut result =
                    self.pinyin_candidates(&abbrev.pinyin, Some(display), None, None, at_ms)?;
                map_shuangpin_consumed(&mut result, abbrev, raw, display.len(), leading);
                return Ok(result);
            }
            // 翻不了（不是双拼）：只给原始串
            let mut result = Vec::new();
            self.append_raw_candidate(display, &mut result);
            for c in &mut result {
                c.consumed = raw.len();
            }
            return Ok(result);
        };
        // 双拼里每个音节固定两键：配成对的音节已经打全，不能再当前缀补成别的音节
        // （lo'ji 的 ji 不是 jiu 的前缀）；只有奇数键末尾悬空的声母才需要补全（vsg -> zhong'g）。
        let pairs = display
            .bytes()
            .filter(|&b| scheme.is_key(b.to_ascii_lowercase()))
            .count()
            / 2;
        // 有重码（lo / luo）时，各读法的束搜索结果在这里按分数合并，再一起走全拼后面那套按位置排的
        // 步骤（选过的提前、原始串和英文的位置、整句和句首词的穿插、翻页长尾）。不能等排完再按分数
        // 重排或尾追加：重排会把这些位置全打乱，尾追加会让前一组的长尾把候选数填满（#226：loji 里
        // lo 读法硬凑的「咯 | 就」排在 luo 读法打全的「逻辑」前面）。
        let (primary, found) = if variants.len() == 1 {
            (first, None)
        } else {
            let max = self.config.max_candidates.max(1);
            let mut best: Option<(usize, f64)> = None;
            let mut merged = Vec::new();
            for (i, v) in variants.iter().enumerate() {
                let graph = SyllableGraph::from_shuangpin(&v.pinyin, pairs);
                let found = self.query_shuangpin(&graph, at_ms)?;
                let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
                if best.is_none_or(|(_, s)| top > s) {
                    best = Some((i, top));
                }
                merged.extend(found);
            }
            let mut merged = dedupe_by_text(merged);
            merged.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.text.cmp(&b.text))
            });
            merged.truncate(max);
            // 第一名所在的读法当主读法：句首词、翻页长尾和用掉的键数都按它算
            (&variants[best.map_or(0, |b| b.0)], Some(merged))
        };
        let graph = SyllableGraph::from_shuangpin(&primary.pinyin, pairs);
        let mut result = self.pinyin_candidates(
            &primary.pinyin,
            Some(display),
            Some(&graph),
            found,
            at_ms,
        )?;
        map_shuangpin_consumed(&mut result, primary, raw, display.len(), leading);
        if let Some(abbrev) = abbrev.filter(|a| a.ends.len() <= SHUANGPIN_ABBREV_MAX_KEYS) {
            self.add_shuangpin_abbrev_words(&abbrev, raw, display, leading, &mut result, at_ms)?;
        }
        Ok(result)
    }

    /// 双拼读得通、同样的键也能当简拼时（小鹤的 `zg`：zeng 和 z'g），把简拼对得上的词加进双拼的候选。
    ///
    /// 「只能加」（docs/ENGINE-INVARIANTS.md）：双拼读出来的有词时，它的候选一个不少、先后不变，
    /// 简拼的词（只要词库里够常用的整词，不要几个字硬凑的，最多 [`SHUANGPIN_ABBREV_WORDS`] 个）
    /// 插在它的前 [`SHUANGPIN_ABBREV_AFTER`] 个后面；双拼读出来的一个认识的词都没有时，
    /// 简拼的候选整个排在前面，和读不通时一样。
    fn add_shuangpin_abbrev_words(
        &self,
        abbrev: &crate::shuangpin::Decoded,
        raw: &str,
        display: &str,
        leading: usize,
        result: &mut Vec<Candidate>,
        at_ms: u64,
    ) -> Result<()> {
        let known = |c: &Candidate| {
            !is_raw_candidate(c) && !c.words.is_empty() && c.words.iter().all(|w| w.known)
        };
        if !result.iter().any(known) {
            let mut front =
                self.pinyin_candidates(&abbrev.pinyin, Some(display), None, None, at_ms)?;
            map_shuangpin_consumed(&mut front, abbrev, raw, display.len(), leading);
            front.retain(|c| !result.iter().any(|r| r.text == c.text));
            result.splice(0..0, front);
            result.truncate(self.config.max_candidates.max(1));
            return Ok(());
        }
        let keys = abbrev.ends.len();
        let mut words: Vec<Candidate> = self
            .query_plain(&abbrev.pinyin, false, at_ms)?
            .into_iter()
            .filter(|c| {
                c.words.len() == 1
                    && c.words[0].known
                    && c.features.typo_count == 0.0
                    && c.pinyin.split_whitespace().count() == keys
            })
            .collect();
        if self.config.traditional {
            self.apply_traditional(&mut words);
        }
        words.retain(|c| !result.iter().any(|r| r.text == c.text));
        words.retain(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ);
        // 候选满了也不挤掉双拼读出来的（翻页长尾最后的生僻字）
        let room = self.config.max_candidates.max(1).saturating_sub(result.len());
        words.truncate(SHUANGPIN_ABBREV_WORDS.min(room));
        if words.is_empty() {
            return Ok(());
        }
        for c in &mut words {
            c.consumed = raw.len();
        }
        let at = SHUANGPIN_ABBREV_AFTER.min(result.len());
        result.splice(at..at, words);
        Ok(())
    }

    /// 全拼的完整流程。`raw_display` 给了的话（双拼），原始串候选用它而不是 raw。
    /// `shuangpin_graph` 给了的话，整句、句首词和翻页候选共用双拼的音节边界。
    /// `found` 给了的话（双拼几种读法合并好的束搜索结果）不再查一遍，直接接着排。
    fn pinyin_candidates(
        &self,
        raw: &str,
        raw_display: Option<&str>,
        shuangpin_graph: Option<&SyllableGraph>,
        found: Option<Vec<Candidate>>,
        at_ms: u64,
    ) -> Result<Vec<Candidate>> {
        let display = raw.trim();
        let normalized = display.to_ascii_lowercase();
        let plain = found.is_none() && shuangpin_graph.is_none() && raw_display.is_none();
        let mut result = match found {
            Some(found) => found,
            None => match shuangpin_graph {
                Some(graph) => self.query_shuangpin(graph, at_ms)?,
                None => self.query_plain(&normalized, raw_display.is_none() && self.config.completion, at_ms)?,
            },
        };
        // 最后几个字母当首字母的读法（shejifa 的「设计方案」）另外搜，排序的步骤都走完了再加进来：只加，不动原来的先后
        let tail = if plain {
            self.tail_initials(&normalized, &result, at_ms)?
        } else {
            TailInitials::default()
        };

        protect_exact_input(&mut result);
        completions_after_exact_words(&mut result);
        typos_after_typed(&mut result);
        fuzzy_after_exact_word(&mut result);
        promote_picked(&mut result);
        pin_single_initial(&normalized, &mut result);
        self.promote_custom(&mut result);
        self.append_raw_candidate(raw_display.unwrap_or(display), &mut result);
        let english_only = drop_forced_chinese(&mut result);
        if self.config.traditional {
            self.apply_traditional(&mut result);
        }
        for candidate in &mut result {
            candidate.consumed = raw.len();
        }
        if english_only {
            // 打的是英文词（iphone、hello）：硬解出来的中文都去掉了，也不补句首词
            return Ok(result);
        }
        if self.config.prefix_candidates > 0 {
            let leading = raw.len() - raw.trim_start().len();
            let mut prefix = self.prefix_candidates(&normalized, shuangpin_graph)?;
            if shuangpin_graph.is_none() {
                let _ = prefix_on_syllable_boundaries(&result, &normalized, &mut prefix);
            }
            for candidate in &mut prefix {
                candidate.consumed = leading + letters_to_bytes(display, candidate.consumed);
                if self.config.traditional {
                    if let Ok(conv) = self.converter.read() {
                        if !conv.is_empty() {
                            candidate.text = conv.convert(&candidate.text);
                        }
                    }
                }
            }
            if let Some(mut head) = sentence_head(&result, &normalized).filter(|head| {
                shuangpin_graph
                    .is_none_or(|graph| graph.input().forced_boundaries.contains(&head.consumed))
            }) {
                head.text = self.shown_text(&head.text);
                head.consumed = leading + letters_to_bytes(display, head.consumed);
                prefix.insert(0, head);
            }
            compose_candidates(&mut result, prefix, self.config.max_candidates.max(1));
        }
        if self.config.more_candidates {
            self.append_more_candidates(
                raw,
                &normalized,
                shuangpin_graph,
                raw_display.is_none(),
                &mut result,
            )?;
        }
        // 最后几步：纠错候选的名额和位置，加上最后几个字母当首字母的读法，冷僻读音的字不排最前。
        // 放在所有按位置挪候选的步骤之后，没有谁能再把它们冲掉
        settle_corrections(&mut result, raw.len());
        if !tail.is_empty() {
            let mut tail = tail;
            if self.config.traditional {
                self.apply_traditional(&mut tail.near);
                self.apply_traditional(&mut tail.far);
            }
            add_tail_initials(&mut result, tail, raw.len(), self.config.max_candidates.max(1));
        }
        self.rare_reading_not_first(&mut result);
        Ok(result)
    }

    /// 句首词候选：从输入开头起、但没有用完整个输入的词。
    ///
    /// candidate.consumed 先存「用掉的字母数」，由调用方换算成字节。
    fn prefix_candidates(
        &self,
        normalized: &str,
        shuangpin_graph: Option<&SyllableGraph>,
    ) -> Result<Vec<Candidate>> {
        let pinyin_graph;
        let graph = if let Some(shuangpin_graph) = shuangpin_graph {
            shuangpin_graph
        } else {
            let Some(graph) = self.pinyin_word_graph(normalized, false, true) else {
                return Ok(Vec::new());
            };
            pinyin_graph = graph;
            &pinyin_graph
        };
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if self.config.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let words = crate::beam::first_words(
            graph,
            lexicon,
            &self.config.beam,
            self.config.prefix_candidates,
        );
        Ok(words
            .into_iter()
            .map(|(word, cost)| Candidate {
                text: word.text.clone(),
                pinyin: word.pinyin.clone(),
                score: -cost,
                features: Feature {
                    typo_count: word.typos as f32,
                    typo: if word.typos > 0 { 1.0 } else { 0.0 },
                    ..Feature::default()
                },
                consumed: word.end,
                words: vec![CandidateWord {
                    text: word.text,
                    pinyin: word.pinyin,
                    freq: word.freq,
                    known: true,
                }],
            })
            .collect())
    }

    /// 全拼候选补词用的图。查句首词时只用补全来判断是否需要简拼。
    fn pinyin_word_graph(
        &self,
        normalized: &str,
        completion: bool,
        prefix_only: bool,
    ) -> Option<SyllableGraph> {
        let parsed = parse(normalized).ok()?;
        if parsed.is_empty() || (prefix_only && parsed.len() < 2) {
            return None;
        }
        let options = GraphOptions {
            mode: GraphMode::Full,
            allow_erhua: true,
            typo: self.config.typo_correction && !self.config.shuangpin,
            completion,
        };
        let full = SyllableGraph::build(&parsed, options);
        if full.typed_in_full(true) || !self.config.jianpin_fallback {
            return Some(full);
        }
        let explained = if prefix_only {
            SyllableGraph::build(
                &parsed,
                GraphOptions {
                    typo: false,
                    completion: true,
                    ..options
                },
            )
            .explained_by_pinyin(true)
        } else {
            full.explained_by_pinyin(true)
        };
        // 有两张时用全拼混简拼那张：两种读法的句首词、单字它都有
        Some(abbrev_graphs(&parsed, explained).pop().unwrap_or(full))
    }

    /// 主搜索（[`Engine::run_query`]）试过的简拼图里，[`Engine::pinyin_word_graph`] 没给（`graph` 不是）的那些。
    ///
    /// `kda` 两张都试（看答案、科大），`graph` 是全拼混简拼那张；`nanrd` 试了全拼混简拼（男人的），`graph` 却是全拼那张，
    /// 句首词「男儿」要从它里面查。
    fn other_abbrev_graphs(&self, graph: &SyllableGraph) -> Vec<SyllableGraph> {
        let full = graph.mode() == GraphMode::Full;
        if !self.config.jianpin_fallback || (full && graph.typed_in_full(false)) {
            return Vec::new();
        }
        let mut graphs = abbrev_graphs(graph.input(), full && graph.explained_by_pinyin(false));
        graphs.retain(|g| g.mode() != graph.mode());
        graphs
    }

    /// 翻页用的长尾：前面几页之后，把输入能对上的词全补上，直到 `max_candidates`。
    ///
    /// 顺序：整个输入的同音词（按词频）→ 句首词（长的在前）→ 第一个音节的常用单字 →
    /// 换一种切法才对得上的词（houxuanci 的「后续」）→ 第一个音节的生僻字 →
    /// 换一种切法才对得上的单字。前面已经有的不重复；排第一的结果没纠错时不补纠错出来的词。
    ///
    /// 输入框里显示的切法（ling'lian'jie）是用户看着打的那一种：整句不对时接下来多半是
    /// 按这个切法一个字一个字选，所以它的常用字排在换切法的词（ling li | an jie 的「凌厉」）
    /// 前面，换切法的单字放到最后。
    fn append_more_candidates(
        &self,
        raw: &str,
        normalized: &str,
        shuangpin_graph: Option<&SyllableGraph>,
        completion: bool,
        result: &mut Vec<Candidate>,
    ) -> Result<()> {
        let max = self.config.max_candidates.max(1);
        let display = raw.trim();
        let pinyin_graph;
        let graph = if let Some(shuangpin_graph) = shuangpin_graph {
            shuangpin_graph
        } else {
            let Some(graph) = self.pinyin_word_graph(normalized, completion, false) else {
                return Ok(());
            };
            pinyin_graph = graph;
            &pinyin_graph
        };
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if self.config.fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let mut words = crate::beam::all_first_words(graph, lexicon, &self.config.beam, max);
        let total = graph.len();
        // 用完整个输入的词，主搜索试过的读法都要补：束搜索只留最前面的十几条，剩下的只有这里能找回来
        if shuangpin_graph.is_none() {
            for other in self.other_abbrev_graphs(graph) {
                let found = crate::beam::all_first_words(&other, lexicon, &self.config.beam, max);
                words.extend(found.into_iter().filter(|(word, _)| word.end >= total));
            }
        }
        if words.is_empty() {
            return Ok(());
        }
        let exact_top = result
            .iter()
            .find(|c| !is_raw_candidate(c))
            .map(|c| c.features.typo_count == 0.0)
            .unwrap_or(false);
        let to_candidate = |word: BeamWord, cost: f64| Candidate {
            text: word.text.clone(),
            pinyin: word.pinyin.clone(),
            score: -cost,
            features: Feature {
                typo_count: word.typos as f32,
                typo: if word.typos > 0 { 1.0 } else { 0.0 },
                ..Feature::default()
            },
            consumed: word.end,
            words: vec![CandidateWord {
                text: word.text,
                pinyin: word.pinyin,
                freq: word.freq,
                known: true,
            }],
        };
        let mut whole = Vec::new();
        let mut homophones = Vec::new();
        let mut heads = Vec::new();
        for (word, cost) in words {
            if exact_top && word.typos > 0 {
                continue;
            }
            if word.end >= total {
                // 打全了、整个输入正好是词库里的一个词（两个音节以上）：同音词
                let exact = word.typos == 0
                    && word.completion == 0
                    && word.abbrev == 0
                    && !word.jianpin
                    && word.syllable_count >= 2;
                // 第一名是纠错出来的时也一样（`taa` 的「她啊」不能排到补全出来的「他爱」后面）
                if exact {
                    homophones.push(to_candidate(word, cost));
                } else {
                    whole.push(to_candidate(word, cost));
                }
            } else if word.completion == 0 {
                heads.push(to_candidate(word, cost));
            }
        }
        whole.sort_by(|a, b| b.score.total_cmp(&a.score)); // 几张图来的按代价排在一起
        // 句首词只留在音节边界上的（不把一个音节拆开）
        let other_splits = if shuangpin_graph.is_some() {
            Vec::new()
        } else {
            let splits = prefix_on_syllable_boundaries(result, normalized, &mut heads);
            if self.config.shuangpin {
                Vec::new()
            } else {
                splits
            }
        };
        let leading = raw.len() - raw.trim_start().len();
        let mut seen: HashMap<String, ()> = result.iter().map(|c| (c.text.clone(), ())).collect();
        let converter = if self.config.traditional {
            self.converter.read().ok()
        } else {
            None
        };
        // 同音词全部排在句首词和单字前面，接在束搜索给出的整词后面。束搜索只留分数最高的
        // 十来条，名额常被纠错、补全出来的高频词占掉（tongde 的「用的、听得、功德」），
        // 词库里打全了就对得上的词（通的、大创、超梦）反而掉到单字后面，只能一个字一个字选。
        // 两个音节的同音词最多三十来个（按使用频率算 90% 的输入不超过 8 个），不会把单字挤得太远。
        // 原始串/英文候选先拿出来，插完再放回原来的位置（英文词排第 6 的还排第 6）
        let mut raws: Vec<(usize, Candidate)> = Vec::new();
        let mut i = 0;
        while i < result.len() {
            if is_raw_candidate(&result[i]) {
                raws.push((i + raws.len(), result.remove(i)));
            } else {
                i += 1;
            }
        }
        let mut at = result
            .iter()
            .rposition(|c| c.consumed >= raw.len() && c.features.typo_count == 0.0)
            .map_or(usize::from(!exact_top && !result.is_empty()), |i| i + 1);
        // 三个音节以上的同音词还要排在读音一样、几个词拼出来的整句前面（qidongqi：启动器 在 启动 | 其
        // 前面），和 protect_exact_input 对束搜索结果做的一样；用户选过的整句不动。
        // 有音节更少、够常用的整词时（jieran 的「截然」），换切法才对得上的长词（己二胺）不往前提
        let fewest = fewest_exact_syllables(result)
            .into_iter()
            .chain(
                homophones
                    .iter()
                    .filter(|c| c.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                    .map(|c| c.pinyin.split_whitespace().count()),
            )
            .min();
        for mut candidate in homophones {
            let syllables = candidate.pinyin.split_whitespace().count();
            let long = syllables >= EXACT_LONG_SYLLABLES
                && candidate.words[0].freq >= EXACT_LONG_MIN_FREQ
                && fewest.is_none_or(|n| syllables <= n);
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = raw.len();
            // 拼的整句连起来就是比它常用的词时不往前插（shenmede 的「什么 | 的」前面不插「什么德」）
            let stitched = result[..at].iter().position(|c| {
                long && c.consumed >= raw.len()
                    && yields_to_word(c, &candidate)
                    && c.features.history_use_count == 0.0
                    && same_syllables(c, &candidate)
            });
            // 打全了、够常用的整词不排在补全出来的候选后面（和 protect_exact_input 对束搜索结果做的一样）：
            // 束搜索的名额被补全的词占满时（qingkuan：情况、请况、轻狂……），「请款」只能从这里补进来，
            // 以前插在全部补全候选后面
            let before_completion = (candidate.words[0].freq >= EXACT_PROTECT_MIN_FREQ)
                .then(|| {
                    result[..at].iter().position(|c| {
                        c.consumed >= raw.len()
                            && c.features.prefix_completion > 0.0
                            && c.features.history_use_count == 0.0
                    })
                })
                .flatten();
            let place = match (stitched, before_completion) {
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).unwrap_or(at),
            };
            result.insert(place, candidate);
            at += 1;
        }
        for (i, c) in raws {
            let i = i.min(result.len());
            result.insert(i, c);
        }
        // 超出上限时从后面去掉（原始串/英文候选不动）
        while result.len() > max {
            match result.iter().rposition(|c| !is_raw_candidate(c)) {
                Some(i) if result.len() > 1 => {
                    result.remove(i);
                }
                _ => break,
            }
        }
        // 长尾按 TailTier 分层排：层与层之间按层，同一层里保持束搜索给的顺序
        let single = |c: &Candidate| c.text.chars().count() == 1;
        let mut tail: Vec<(TailTier, Candidate)> = whole
            .into_iter()
            .map(|c| (TailTier::Whole, c))
            .collect();
        for c in heads {
            let tier = match (single(&c), is_rare_char(&c)) {
                (false, _) => TailTier::HeadWord,
                (true, false) => TailTier::HeadChar,
                (true, true) => TailTier::RareChar,
            };
            tail.push((tier, c));
        }
        for c in other_splits {
            let tier = if single(&c) {
                TailTier::OtherSplitChar
            } else {
                TailTier::OtherSplitWord
            };
            tail.push((tier, c));
        }
        tail.sort_by_key(|(tier, _)| *tier); // 稳定排序：同一层里的先后不变
        // 同字时留照着打的那条（同 compose_candidates）：haio 里把 o 当成多按的键纠出来的整词「骸」（hai）已经在前面了，
        // 长尾里照着打的句首字「骸」（hai，o 留着接着打）以前被它按字去重掉。排第一的那条不动
        {
            let typed_tail: std::collections::HashSet<&str> = tail
                .iter()
                .filter(|(_, c)| c.features.typo_count == 0.0)
                .map(|(_, c)| c.text.as_str())
                .collect();
            let first = result.iter().position(|c| !is_raw_candidate(c));
            let mut index = 0usize;
            result.retain(|c| {
                let at = index;
                index += 1;
                let replaced = Some(at) != first
                    && c.features.typo_count > 0.0
                    && typed_tail.contains(c.text.as_str());
                if replaced {
                    seen.remove(&c.text);
                }
                !replaced
            });
        }
        for (_, mut candidate) in tail {
            if result.len() >= max {
                break;
            }
            if let Some(conv) = converter.as_ref().filter(|c| !c.is_empty()) {
                candidate.text = conv.convert(&candidate.text);
            }
            if seen.insert(candidate.text.clone(), ()).is_some() {
                continue;
            }
            candidate.consumed = if candidate.consumed >= total {
                raw.len()
            } else {
                leading + letters_to_bytes(display, candidate.consumed)
            };
            result.push(candidate);
        }
        for i in 1..result.len() {
            if result[i].score >= result[i - 1].score {
                result[i].score = result[i - 1].score - 1e-3;
            }
        }
        Ok(())
    }

    /// 全拼下输入能否不靠纠错、补全切成完整音节。
    fn is_plain_pinyin(&self, display: &str) -> bool {
        if self.config.shuangpin {
            return false;
        }
        let Ok(parsed) = parse(&display.to_ascii_lowercase()) else {
            return false;
        };
        SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        )
        .has_complete_path()
    }

    /// 英文/未登录输入：保证原始输入本身可以作为候选上屏。
    ///
    /// 放在第几位：
    /// - 特意打成大写的（[`deliberate_case`]：AI、PDF、T 恤的 T；词表里的 MySQL、OpenAI）排第一，
    ///   不管能不能读成拼音；
    /// - 认识的英文词看前面的中文是怎么来的（[`english_position`]）：硬凑的（hello、github、reporter）
    ///   英文排第一，没打完的（bug、diy）排第二，本来就是这么拼的（she、long）排第六；
    /// - 不认识的串：拼音完整就不出，中文全是未登录兜底时排第一，中文纠了 2 处以上排第二，其余垫底。
    ///
    /// 原始串一定留在列表里，不会被截断挤掉。
    fn append_raw_candidate(&self, display: &str, candidates: &mut Vec<Candidate>) {
        if !self.config.english_candidate || display.is_empty() || display.len() > 32 {
            return;
        }
        if !display.bytes().any(|b| b.is_ascii_alphabetic()) {
            return;
        }
        // 用户从候选框里选够次数、收下的英文原串（Verah）优先于内置词表
        let key = display.to_ascii_lowercase();
        let user_word = self
            .user_english
            .read()
            .ok()
            .and_then(|m| m.get(&key).filter(|w| w.learned).map(|w| w.text.clone()));
        let learned = user_word.is_some();
        // 全小写输入且词表里有标准写法时用标准写法（github -> GitHub）
        let english = user_word.or_else(|| {
            self.english
                .read()
                .ok()
                .and_then(|m| m.get(&key).cloned())
        });
        let text = match &english {
            Some(word) if display.bytes().all(|b| !b.is_ascii_uppercase()) => word.clone(),
            _ => display.to_string(),
        };
        let deliberate = deliberate_case(display, english.is_some());
        if deliberate {
            candidates.retain(|c| c.text != text);
        } else if candidates
            .iter()
            .any(|c| c.text.eq_ignore_ascii_case(&text))
        {
            // 同字的只有几个词拼的整句时不算重复（aa 的「A | A」：词库里字母 A 读 a）：它是硬凑的，后面排序时会被去掉，
            // 英文词却因为它没加进来，两个都没了。去掉它，照常放英文词
            if candidates
                .iter()
                .any(|c| c.text.eq_ignore_ascii_case(&text) && !is_sentence(c))
            {
                return;
            }
            candidates.retain(|c| !c.text.eq_ignore_ascii_case(&text));
        }
        // 不认识的串才用：输入本身是不是一串完整的拼音（nihao），或者已经有不靠纠错和
        // 补全的完整中文候选（双拼下只能看后者）
        // 硬凑的简拼（he l l o -> 合理了哦）不算
        let exact = self.is_plain_pinyin(display)
            || candidates.iter().any(|c| {
                c.features.coverage_score >= 1.0
                    && c.features.typo_count == 0.0
                    && c.features.prefix_completion == 0.0
                    && !c.words.iter().any(|w| !w.known)
                    && !is_squeezed_jianpin(c)
            });
        // 打了大写（Hello、Verah）却只能硬凑成简拼（he l l o -> 合理了哦）、靠纠错
        // （Verah -> ve'ra'h -> 个大和）或未登录单字：要的是原样上屏。
        // 有靠纠错才凑出来的词时中文排第二也容易误按空格，所以只要纠了错就算。
        let literal = display.bytes().any(|b| b.is_ascii_uppercase())
            && candidates.first().is_some_and(|c| {
                is_squeezed_jianpin(c)
                    || c.features.typo_count > 0.0
                    || !c.words.iter().any(|w| w.known)
            });
        let top_typos = candidates
            .first()
            .map(|c| c.features.typo_count)
            .unwrap_or(0.0);
        let has_known_word = candidates
            .first()
            .map(|c| c.words.iter().any(|w| w.known))
            .unwrap_or(false);
        let usual = if learned {
            // 用户自己从候选框里选够次数收下的（Verah）：打 verah 就是要它，
            // 除非排第一的就是照打全的词（long -> 龙、she -> 社），中文照旧排前面
            let chinese = candidates.first().is_some_and(is_typed_word);
            Some(if chinese { BEHIND_CHINESE } else { 0 })
        } else if english.is_some() {
            Some(english_position(candidates, self.config.shuangpin))
        } else if exact {
            // 拼音完整的中文，原始拼音串没必要出现
            if !deliberate {
                return;
            }
            None
        } else if !has_known_word {
            Some(0)
        } else if literal {
            Some(0)
        } else if top_typos >= 2.0 {
            Some(1)
        } else {
            None
        };
        let position = if deliberate { Some(0) } else { usual };
        let max = self.config.max_candidates.max(1);
        let at = position.unwrap_or(candidates.len()).min(candidates.len());
        // 分数夹在前后两个候选之间，后面无论怎么重新排序（繁体转换会重排）位置都不变
        let score = match (
            at.checked_sub(1).and_then(|i| candidates.get(i)),
            candidates.get(at),
        ) {
            (None, None) => -1.0,
            (None, Some(next)) => next.score + 1.0,
            (Some(prev), None) => prev.score - 1.0,
            (Some(prev), Some(next)) => (prev.score + next.score) / 2.0,
        };
        let raw = Candidate {
            text,
            // 只是因为打了大写才排第一的不记选词（没有拼音就当原样上屏，见 session.rs 的 commit_with）：
            // 打了几次 BUG，说明不了小写的 bug 也不是「不过」
            pinyin: if usual == position {
                display.to_ascii_lowercase()
            } else {
                String::new()
            },
            score,
            features: Feature::default(),
            words: vec![CandidateWord {
                text: display.to_string(),
                pinyin: String::new(),
                freq: 0.0,
                known: english.is_some(),
            }],
            consumed: display.len(),
        };
        candidates.insert(at, raw);
        if candidates.len() > max {
            // 截掉的是原始串以外的最后一个
            let drop = if at == candidates.len() - 1 {
                candidates.len() - 2
            } else {
                candidates.len() - 1
            };
            candidates.remove(drop);
        }
    }

    fn query_shuangpin(&self, graph: &SyllableGraph, at_ms: u64) -> Result<Vec<Candidate>> {
        let fuzzy = self.config.fuzzy;
        let mut found = self.query_once(graph, at_ms, fuzzy)?;
        if graph.edges_from(0).iter().any(|edge| edge.completion > 0) {
            self.keep_exact_syllable(graph, &mut found, at_ms, fuzzy)?;
        }
        Ok(found)
    }

    /// 单条全拼输入的完整查询（精确 + 可选模糊音）。
    ///
    /// 模糊音视图里精确读音和模糊读音都有（模糊词扣 `fuzzy_penalty`），一次搜索就够了，
    /// 两种读音的词按各自的分数排在一起。
    fn query_plain(
        &self,
        normalized: &str,
        completion: bool,
        at_ms: u64,
    ) -> Result<Vec<Candidate>> {
        self.run_query(normalized, at_ms, self.config.fuzzy, completion)
    }

    /// 跑一次查询；fuzzy=true 时精确读音和模糊音读音的词一起搜。
    ///
    /// 末音节补全（zhongg -> 中国、zhonggu -> 中国）和纠错都做成了音节图里的边，
    /// 一次搜索就能同时给出精确、补全、纠错三类候选。
    fn run_query(
        &self,
        normalized: &str,
        at_ms: u64,
        fuzzy: bool,
        completion: bool,
    ) -> Result<Vec<Candidate>> {
        let parsed = parse(normalized)?;
        if parsed.is_empty() {
            return Ok(Vec::new());
        }
        let typo = self.config.typo_correction && !self.config.shuangpin;
        let full = SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo,
                completion,
            },
        );
        // 不靠补全、纠错就能完整解析：直接用全拼。
        // 但能切成音节不等于用户打全了：ng、hm 多半是两个声母（那个、还没），shurfa 的 r 多半是「入」的声母
        // （输入法，#330），oe 多半是「偶尔」，见 [`SyllableGraph::typed_in_full`]。这些、还有一个认识的词都凑不出来的，
        // 接着试简拼，两边按分数比。花儿好（huarhao）这种照旧比得过。
        let mut full_found = None;
        if full.has_exact_path() {
            let mut found = self.query_once(&full, at_ms, fuzzy)?;
            self.keep_exact_syllable(&full, &mut found, at_ms, fuzzy)?;
            if !fuzzy && self.config.fuzzy_fallback && !self.config.shuangpin {
                self.fuzzy_fallback(&full, &mut found);
            }
            let any_known = found.iter().any(|c| !c.words.is_empty() && c.words.iter().all(|w| w.known));
            if !self.config.jianpin_fallback || (any_known && full.typed_in_full(false)) {
                return Ok(found);
            }
            full_found = Some(found);
        }
        // 否则简拼（zg、jzm）、全拼混简拼（kyi、yongzwen）与全拼补全/纠错都试，按分数合并
        let mut merged: Vec<Candidate> = Vec::new();
        if self.config.jianpin_fallback {
            for jianpin in abbrev_graphs(&parsed, full.explained_by_pinyin(false)) {
                let mut found = self.query_once(&jianpin, at_ms, fuzzy)?;
                if !all_consonants(&parsed) {
                    // 有元音的串里拿声母、单个字母兜底凑出来的（h e l l o -> "hello"）没有意义
                    found.retain(|c| c.words.iter().all(|w| w.known));
                }
                merged.extend(found);
            }
        }
        if let Some(found) = full_found {
            merged.extend(found);
        } else if full.has_complete_path() {
            merged.extend(self.query_once(&full, at_ms, fuzzy)?);
        }
        let mut result = dedupe_by_text(merged);
        result.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        keep_typed_out(&parsed, &mut result);
        result.truncate(self.config.max_candidates.max(1));
        Ok(result)
    }

    /// 前面照着全拼打全、最后几个字母各当一个字的首字母的读法（[`SyllableGraph::tail_initials`]）：`xinxiaq` 的
    /// 「信息安全」、`shejifa` 的「设计方案」、`bangy` 的「半个月」、`baozh` 的「包装盒」、`shipaq` 的「食品安全」。
    ///
    /// 全拼读得通时主搜索不试简拼，这些词整个出不来。全拼读不通的（`biaozda`，z 单独不是音节）主搜索试了全拼混简拼，
    /// 可那张图上前一个字母能和它拼成音节的 a、o、e 不当首字母（[`SyllableGraph`] 的 `vowel_starts_syllable`，
    /// 不然每个元音多一条岔路），最后的 a 只读成 da，「标准答案」也出不来；所以这里不管读不读得通都搜。
    /// 只留每个词词库里都有的。`found` 是主搜索的结果（还没经过排序的步骤），拿来和这里的比：和照着打的第一名
    /// 分数差不到 [`TAIL_NEAR_GAP`]、是词库里的词、又比它常用的算「近」；别的只留词库里的词，几个词拼的不要。
    /// 双拼不走这里（双拼的简拼另有 [`Engine::add_shuangpin_abbrev_words`]）。
    fn tail_initials(&self, normalized: &str, found: &[Candidate], at_ms: u64) -> Result<TailInitials> {
        if self.config.shuangpin || !self.config.jianpin_fallback {
            return Ok(TailInitials::default());
        }
        let Ok(parsed) = parse(normalized) else {
            return Ok(TailInitials::default());
        };
        let Some(graph) = SyllableGraph::tail_initials(&parsed) else {
            return Ok(TailInitials::default());
        };
        // 不让神经语言模型打分：每键要多一毫秒，加进来的又只有词库里的词（几个词拼的不要），用不着它挑哪串更顺。
        // 模型的分是相对每次查询里它最看好的那条算的（那条记 0），不打分全记 0，和主搜索的第一名照样比得了
        let mut tail = self.query_graph(&graph, at_ms, self.config.fuzzy, false)?;
        tail.retain(|c| {
            !c.words.is_empty() && c.words.iter().all(|w| w.known) && !found.iter().any(|f| f.text == c.text)
        });
        tail.sort_by(|a, b| b.score.total_cmp(&a.score));
        // 照着打的第一名（没有照着打的就拿所有候选里分最高的）
        let top = |typed_only: bool| {
            found
                .iter()
                .filter(|c| !is_raw_candidate(c) && (!typed_only || is_typed_reading(c)))
                .max_by(|a, b| a.score.total_cmp(&b.score))
        };
        let best = top(true).or_else(|| top(false));
        let best_score = best.map(|c| c.score);
        let best_freq = best.and_then(word_freq);
        let mut out = TailInitials::default();
        for c in tail {
            let close = best_score.is_none_or(|best| best - c.score <= TAIL_NEAR_GAP);
            // 词库里的词、又比照着打的第一名常用才往前放：打一半的 `nanh`（男孩）不出「那你还」，`jinh`（进化）不出
            // 「几年后」。几个词拼的不往前放：长句打到一半（`xishuiqingchedene`）照着打的是整句，拼出来的「吸水清澈的女儿」
            // 分数也差不多，可多半是硬凑的
            let commoner = match (word_freq(&c), best_freq) {
                (Some(tail), Some(typed)) => tail > typed,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if close && commoner && out.near.len() < TAIL_NEAR_MAX {
                out.near.push(c);
            } else if word_freq(&c).is_some() {
                out.far.push(c);
            }
        }
        // 差得多的只留词库里的词，最常用的几个：`xianzh` 的「现在还」分最高的切法是「现在 | 还」，照样算词
        out.far.sort_by(|a, b| word_freq(b).unwrap_or(0.0).total_cmp(&word_freq(a).unwrap_or(0.0)));
        out.far.truncate(TAIL_FAR_MAX);
        Ok(out)
    }

    /// 输入正好是一个完整音节，但束搜索的名额全被补全出来的字占了、本音节的字一个也没留下时
    /// （lia：lian、liang、liao 的字几百个，「俩」只有词频 99，以前排第 60 个；dia 的「嗲」也是），
    /// 只按这个音节（不补全、不纠错）再搜一遍，把本音节不是生僻字的字补进来，
    /// 再照 [`exact_syllable_first`] 排在补全出来的字前面（和 den 的「扽」、nou 的「耨」一样）。
    ///
    /// 束搜索里已经有本音节的字时什么都不做，多花的只是很少见的这一种输入上的一次单音节搜索。
    fn keep_exact_syllable(
        &self,
        graph: &SyllableGraph,
        found: &mut Vec<Candidate>,
        at_ms: u64,
        fuzzy: bool,
    ) -> Result<()> {
        let n = graph.len();
        let one_syllable = graph.edges_from(0).iter().any(|e| {
            e.end == n
                && !e.typo
                && e.completion == 0
                && matches!(e.kind, EdgeKind::Full { erhua: false, .. })
        });
        let exact_char = |c: &Candidate| {
            c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.words.len() == 1
                && c.words[0].known
                && !c.pinyin.contains(' ')
        };
        if !one_syllable || found.iter().any(exact_char) {
            return Ok(());
        }
        let exact = SyllableGraph::build(
            graph.input(),
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: false,
                typo: false,
                completion: false,
            },
        );
        let mut extra: Vec<Candidate> = self
            .query_once(&exact, at_ms, fuzzy)?
            .into_iter()
            .filter(|c| exact_char(c) && !is_rare_char(c))
            .filter(|c| !found.iter().any(|f| f.text == c.text))
            .collect();
        if extra.is_empty() {
            return Ok(());
        }
        // 放在最前面，分数抬到刚好高过原来的第一名：原来那些候选之间的分差不动
        // （compose_candidates 按分差判断硬凑的整句）；不再整体走 exact_syllable_first，
        // 它会把换切法凑出来的整句（li | a 的「理啊」）也当成本音节的提到前面
        if let Some(top) = found.first().map(|c| c.score) {
            let k = extra.len();
            for (i, c) in extra.iter_mut().enumerate() {
                c.score = top + 1e-3 * (k - i) as f64;
            }
        }
        found.splice(0..0, extra);
        found.truncate(self.config.max_candidates.max(1));
        Ok(())
    }

    /// 模糊音关着时的兜底：精确读音的第一名偏弱（几个词硬凑的、纠错或补全出来的），
    /// 而输入按模糊音读是个常用词（yingai -> 应该、shengme -> 什么、zidao -> 知道）时，
    /// 把这个词（最多两个）加进候选，比第一名高出 [`FUZZY_FALLBACK_LEAD`] 才加。
    ///
    /// 没有上文、照着打的读法里有够常用的整词（[`is_exact_frequent_word`]）时也查，兜底的词排在第一个这样的词后面
    /// （[`fuzzy_after_exact_word`]：penyou 出「喷油、朋友」），只是「加」一个候选：比那个词分高就给，
    /// 不用高出 [`FUZZY_FALLBACK_LEAD`]（banman 的「半满」1170 后面出「帮忙」）；同一个词已经纠错出来、
    /// 排在后面的，按模糊音的分重新放（雾凇 zidao 的「知道」排第十，挪到「自导」后面）。
    /// 以前「喷油」从没放在句首，被句首分扣了 4.2，第一名是硬凑的「盆 | 友」，兜底才给得出来；
    /// 现在没有上文时够常用的整词句首分只加不扣（[`beam::beam_search`]），整词常常就是第一名了。
    /// 照着打的只有生僻词（不到 [`EXACT_PROTECT_MIN_FREQ`]）时照旧不查（单测里 dansi 的「单丝」词频 5）：
    /// 兜底的词会排到它前面，成了替换。
    ///
    /// 只查 2–4 个音节的精确切分，每种切分一次模糊查表，不再跑一遍束搜索。
    fn fuzzy_fallback(&self, graph: &SyllableGraph, found: &mut Vec<Candidate>) {
        // 接着前文打时第一个词不在句首，和精确候选一样不加句首分
        let mid_sentence = !self.context().trim().is_empty();
        // 没有上文时，照着打的读法里够常用的整词：兜底的词最后都排在第一个这样的词后面（[`fuzzy_after_exact_word`]），
        // 这一步时它前面可能还有之后会挪下去的硬凑候选（zidao 的「自 | 到」）。
        // 有上文时不这样比：照着打的词带着和上文搭不搭的特征（xianxi 接在「等我一下我」后面，「纤细」扣 2.45），
        // 兜底的词没有，比起来不公平；那时句首分本来也没加，和以前一样只在第一名偏弱时查
        let exact_word = if mid_sentence {
            None
        } else {
            found.iter().find(|c| is_exact_frequent_word(c)).map(|c| c.score)
        };
        let worth_trying = exact_word.is_some()
            || found.first().is_none_or(|c| {
                c.words.len() >= 2
                    || c.features.typo_count > 0.0
                    || c.features.prefix_completion > 0.0
                    || c.words.iter().any(|w| !w.known)
            });
        let syllables = found
            .first()
            .map_or(0, |c| c.pinyin.split_whitespace().count());
        if !worth_trying || !(2..=4).contains(&syllables) {
            return;
        }
        let top = found.first().map_or(f64::NEG_INFINITY, |c| c.score);
        let bar = exact_word.unwrap_or(top + FUZZY_FALLBACK_LEAD);
        let view = FuzzyLexicon::new(
            self.lexicon.as_ref(),
            self.config.fuzzy_groups,
            FUZZY_FALLBACK_PENALTY,
        );
        let mut segmentations = Vec::new();
        exact_segmentations(graph, 0, 4, &mut Vec::new(), &mut segmentations);
        let mut extra: Vec<Candidate> = Vec::new();
        for segmentation in segmentations.iter().filter(|s| (2..=4).contains(&s.len())) {
            let query: Vec<SyllableQuery> = segmentation.iter().map(|e| e.query()).collect();
            let exact = self.lexicon.lookup_common(&query);
            let pinyin = query.iter().map(|q| q.display()).collect::<Vec<_>>().join(" ");
            for entry in view.lookup_common(&query) {
                // 精确读音也有这个词、而且更常用：不是靠模糊音才有的
                if exact.iter().any(|e| e.word == entry.word && e.freq >= entry.freq) {
                    continue;
                }
                if extra.iter().any(|c| c.text == entry.word) {
                    continue;
                }
                // 和精确读音的整词一样（beam_search）：没有上文时，够常用的词句首分只加不扣。
                // 可不封顶（SENTENCE_START_BOOST_CAP）：兜底的词排在照着打的整词后面，封顶管不着谁排第一；
                // 这里的门槛（模糊音一个音节扣 2.5）是按加满的句首分定的，封了顶「随着」「这是」「我自己」这些
                // 常放在句首的常用词就兜不出来了（shuizhe、zeshi、wozhiji）
                let lm = match self.lm.score(None, &entry.word) {
                    _ if mid_sentence => 0.0,
                    start if entry.freq >= EXACT_PROTECT_MIN_FREQ => start.max(0.0),
                    start => start,
                };
                let feature = Feature {
                    coverage_score: 1.0,
                    lm_score_with_previous_txt: lm as f32,
                    fuzzy: true,
                    ..Feature::default()
                };
                let score = -view.cost(&entry)
                    + self.config.beam.lm_weight * lm
                    + self.ranker.score(&feature) as f64;
                if score < bar {
                    continue;
                }
                // 已经有这个词：有照着打的常用整词、它是纠错或补全出来的、分比模糊音低、用户没选过时，
                // 按模糊音的分重新放（照旧排在那个整词后面）；别的情况不动
                if let Some(old) = found.iter().position(|c| c.text == entry.word) {
                    let c = &found[old];
                    let redo = exact_word.is_some()
                        && old > 0
                        && c.score < score
                        && c.features.history_use_count == 0.0
                        && (c.features.typo_count > 0.0 || c.features.prefix_completion > 0.0);
                    if !redo {
                        continue;
                    }
                    found.remove(old);
                }
                extra.push(Candidate {
                    text: entry.word.clone(),
                    pinyin: pinyin.clone(),
                    score,
                    features: feature,
                    words: vec![CandidateWord {
                        text: entry.word.clone(),
                        pinyin: pinyin.clone(),
                        freq: entry.freq,
                        known: true,
                    }],
                    consumed: 0,
                });
            }
        }
        if extra.is_empty() {
            return;
        }
        extra.sort_by(|a, b| b.score.total_cmp(&a.score));
        extra.truncate(2);
        found.extend(extra);
        found.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.text.cmp(&b.text)));
        found.truncate(self.config.max_candidates.max(1));
    }

    fn query_once(&self, graph: &SyllableGraph, at_ms: u64, fuzzy: bool) -> Result<Vec<Candidate>> {
        self.query_graph(graph, at_ms, fuzzy, true)
    }

    /// [`Engine::query_once`]；`neural` 为 false 时不让神经语言模型打分（全记 0，和每次查询里模型最看好的那条一样）。
    fn query_graph(
        &self,
        graph: &SyllableGraph,
        at_ms: u64,
        fuzzy: bool,
        neural: bool,
    ) -> Result<Vec<Candidate>> {
        // fuzzy 时用包装视图：精确读音之外再加上模糊音读音的词。
        let fuzzy_view;
        let lexicon: &dyn Lexicon = if fuzzy {
            fuzzy_view = FuzzyLexicon::new(
                self.lexicon.as_ref(),
                self.config.fuzzy_groups,
                self.config.fuzzy_penalty,
            );
            &fuzzy_view
        } else {
            self.lexicon.as_ref()
        };
        let start = self.start_word();
        let pairs = self
            .pairs
            .read()
            .map_err(|_| anyhow::anyhow!("pairs lock poisoned"))?;
        // 接着前文打：第一个词不在句首，不加句首分（上文搭配由排序特征 context_bigram_score 管）
        let mid_sentence = !self.context().trim().is_empty();
        let lm = LearnedLm {
            base: self.lm.as_ref(),
            pairs: &pairs,
            readings: &self.readings,
            start: start.as_deref(),
            at_ms,
            mid_sentence,
        };
        let mut paths = beam_search(graph, lexicon, &lm, &self.config.beam);
        if paths.is_empty() {
            return Ok(Vec::new());
        }

        // 有完整覆盖路径时只保留完整覆盖，避免 西an / xi安 这类半拼音候选。
        // 否则退而求其次，保留有部分词典命中的路径；全未登录时保留兜底路径。
        if paths.iter().any(|p| p.coverage >= 1.0) {
            paths.retain(|p| p.coverage >= 1.0);
        } else if paths.iter().any(|p| p.coverage > 0.0) {
            paths.retain(|p| p.coverage > 0.0);
        }
        // 纠错出来的路径里，学过的搭配加了多少分（热度加的在下面算）
        let pair_gain: Vec<f64> = paths
            .iter()
            .map(|p| {
                if p.typos == 0 {
                    return 0.0;
                }
                let words = p.words.iter().map(|w| (w.text.as_str(), w.pinyin.as_str()));
                self.config.beam.lm_weight * lm.learned_bonus(words)
            })
            .collect();
        drop(pairs);

        let best_score = paths
            .iter()
            .map(|p| p.score)
            .fold(f64::NEG_INFINITY, f64::max);

        let as_typed: Vec<Option<usize>> = paths.iter().map(typed_reading_typos).collect();
        let nnlm = if neural {
            self.nnlm_scores(&paths, &as_typed)
        } else {
            vec![0.0; paths.len()]
        };
        let mut candidates: Vec<Candidate> = paths
            .into_iter()
            .zip(nnlm)
            .map(|(path, nnlm)| self.make_candidate(path, best_score, at_ms, nnlm))
            .collect();
        let learned: Vec<f64> = candidates
            .iter()
            .zip(pair_gain)
            .map(|(c, pairs)| if c.features.typo_count > 0.0 { pairs + self.heat_gain(&c.features) } else { 0.0 })
            .collect();
        learning_never_excuses_typos(&mut candidates, &as_typed, &learned);
        typed_reading_first(&mut candidates, &as_typed);

        let mut deduped = dedupe_by_text(candidates);
        deduped.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.text.cmp(&b.text))
        });
        let mut deduped = exact_syllable_first(deduped);
        deduped.truncate(self.config.max_candidates.max(1));
        Ok(deduped)
    }

    /// 一个音节的单字里，排最前的不能是「平时不这么读」的字（不到最常用读音的 [`RARE_READING`]）：`huo` 的「和」、
    /// `huan` 的「还」、`kuai` 的「会」。后面有平时就这么读、词库里又不比它少见的字时，让那个字排它前面。
    ///
    /// 上文的证据已经按读音占比打过折（[`Engine::word_lm_context_score`]、[`Engine::nnlm_scores`]），可是
    /// 「还」「着」这样的字太常用，打完折有时还是最高：占比是平均数，接在名词后面的「还」比平时更可能是 hai，
    /// 模型看不出来。所以再按这条规矩兜一次底。放在整条管线的最后，前面怎么算分、怎么挪都冲不掉
    /// （放在束搜索后面不行：接着「代码」打 zhuo，那时第一名是「住哦」，后面的步骤才把「着」提到第一个）。
    ///
    /// 三种情况不动：这种读音自己常选（按读音学的，见 [`learn`]）；自定义词；和光标前的字拼得成词、
    /// 词里就这么读（「归」后面的「还」）。
    fn rare_reading_not_first(&self, candidates: &mut Vec<Candidate>) {
        let one_char = |c: &Candidate| {
            c.words.len() == 1
                && c.words[0].known
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.features.full_jianpin == 0.0
                && c.text.chars().count() == 1
                && !c.pinyin.contains(' ')
        };
        let Some(first) = candidates.iter().position(one_char) else {
            return;
        };
        let context = self.context();
        let rare = |c: &Candidate| self.readings.in_context(&context, &c.words[0].text, &c.pinyin) < RARE_READING;
        let top = &candidates[first];
        if !rare(top) || is_picked(top) || self.lexicon.is_custom_reading(&top.words[0].text, &top.pinyin) {
            return;
        }
        let usual = |c: &Candidate| {
            one_char(c) && c.pinyin == top.pinyin && c.words[0].freq >= top.words[0].freq && !rare(c)
        };
        let Some(at) = candidates.iter().position(usual) else {
            return;
        };
        let c = candidates.remove(at);
        candidates.insert(first, c);
        make_scores_monotonic(candidates);
    }

    /// 每条路径的神经语言模型特征：log P(整句 | 光标前的文本) 减去这批里最好的那条，≤ 0。
    ///
    /// 模型给的是这串字的概率，不分读音。要的是「这串字、而且是这么读的」，所以再乘上每个字（词）这么读的可能
    /// （[`readings::Readings::in_context`]）：接着「我」，「和」的概率很高，但几乎都是 he，打 huo 时不能全算给它。
    ///
    /// 只算束搜索分数最高的 `nnlm_rerank` 条（模型一步约 1 ms，同一前缀会缓存）；
    /// 其余的给比算过的（没纠错的）最差那条还低一点的值。没有模型时全是 0。
    ///
    /// 「最好的那条」只在纠错最少的「照着打的字母读」的路径里挑（`typed`，见 [`typed_reading_typos`]）：
    /// 接着「我本地」打 `cehao`，模型觉得「的好」比「测好」顺得多，拿「的好」当基准的话，
    /// 「测好」这些没纠错的整句全被扣掉十几分，反倒输给没让模型打分的生僻词。
    /// 比基准还顺的纠错路径记 0，不加分。
    ///
    /// 纠错只能「加」候选：没纠错的路径让不让模型打分、打出来多少，和纠错开不开无关。名额、要不要重排、
    /// 没打分的给多少都只看没纠错的路径，纠错出来的另外再挑 `nnlm_rerank` 条打分。以前两边抢同一批名额：
    /// 接着「新年快乐」打 `wanshir`，纠错开着时「三十日」占了一个，模型最看好的「万事如」排第九没轮上，
    /// 第一个整句从「万事如」换成「万事儿」，「万事如」又因为和它只差最后一个字被去掉。
    fn nnlm_scores(&self, paths: &[BeamPath], typed: &[Option<usize>]) -> Vec<f32> {
        let mut out = vec![0.0f32; paths.len()];
        let limit = self.config.nnlm_rerank;
        if limit == 0 || paths.len() < 2 {
            return out;
        }
        let Some(model) = self.nnlm.read().ok().and_then(|m| m.clone()) else {
            return out;
        };
        let mut order: Vec<usize> = (0..paths.len()).collect();
        order.sort_by(|&a, &b| paths[b].score.total_cmp(&paths[a].score));
        let (picked, plain_picked) = nnlm_targets(paths, &order, limit);
        let head = &paths[picked[0]];
        // 没有上文时只给长输入重排：单独一个词（kexue、jieran）时字级模型只会比较「哪串字常见」，
        // 盖过词库对整词的判断；几个词连起来顺不顺才是它擅长的。见 NNLM_MIN_SYLLABLES
        let syllables: usize = head
            .words
            .iter()
            .map(|w| w.pinyin.split_whitespace().count())
            .sum();
        if syllables < NNLM_MIN_SYLLABLES && self.context().trim().is_empty() {
            return out;
        }
        // 长输入里一半以上的音节是只打了声母、纠错出来或词库不认识的（sdsjdsdsd、asdfghjkl 这类乱按）：
        // 束搜索的整句是硬凑的，字级模型挑哪串更顺也没有意义，每键却要多算几十个字（#227）。
        // 短输入（带上文时也会重排）照算，代价小
        if syllables >= NNLM_MIN_SYLLABLES && weak_syllables(head) * 2 > syllables {
            return out;
        }
        let before = self.context();
        let context = model.context_tokens(&before);
        let texts: Vec<&str> = picked.iter().map(|&i| paths[i].text.as_str()).collect();
        // 「在这儿停下」只给整句输入加：用户打完一整段才选，短词（接着上文逐词打）后面往往还有话
        let end_weight = if syllables >= NNLM_MIN_SYLLABLES {
            f64::from(self.config.nnlm_end_weight)
        } else {
            0.0
        };
        let model_scores: Vec<f64> = if end_weight > 0.0 {
            model
                .score_many_end(&context, &texts)
                .into_iter()
                .map(|(s, stop)| s + end_weight * stop)
                .collect()
        } else {
            model.score_many(&context, &texts)
        };
        let scored: Vec<(usize, f64)> = picked
            .iter()
            .copied()
            .zip(model_scores)
            .map(|(i, s)| {
                let unknown = unknown_single_chars(&model, &paths[i]) as f64;
                (i, s + self.reading_cost(&before, &paths[i]) + NNLM_UNKNOWN_CHAR * unknown)
            })
            .collect();
        let max_of = |it: &mut dyn Iterator<Item = f64>| it.fold(f64::NEG_INFINITY, f64::max);
        let fewest = typed.iter().flatten().copied().min();
        let typed_best = max_of(
            &mut scored
                .iter()
                .filter(|s| fewest.is_some() && typed.get(s.0).copied().flatten() == fewest)
                .map(|s| s.1),
        );
        let best = if typed_best.is_finite() {
            typed_best
        } else {
            max_of(&mut scored[..plain_picked].iter().map(|s| s.1))
        };
        let worst = scored[..plain_picked]
            .iter()
            .map(|s| s.1)
            .fold(f64::INFINITY, f64::min);
        let rest = ((worst - best) - 2.0).max(-NNLM_FLOOR) as f32;
        out.fill(rest);
        for &(i, s) in &scored {
            out[i] = (s - best).clamp(-NNLM_FLOOR, 0.0) as f32;
        }
        out
    }

    /// ln P(这么读 | 这串字)，≤ 0：每个词按这种读音有多常用算。第一个词还看能不能和光标前的字拼成词；
    /// 后面的不用看，拼得成词的话词库里那个词自己就是一条路径。
    fn reading_cost(&self, before: &str, path: &BeamPath) -> f64 {
        let share = |(i, w): (usize, &beam::BeamWord)| match i {
            0 => self.readings.in_context(before, &w.text, &w.pinyin),
            _ => self.readings.share(&w.text, &w.pinyin),
        };
        path.words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.known)
            .map(|w| share(w).max(READING_SHARE_FLOOR).ln())
            .sum()
    }

    /// 词级语言模型下，光标前的文字接这个词的分数（上文排序特征）。
    ///
    /// 上文末尾 1–4 个字里，模型认识的每个后缀都当一次前一个词，取最高分。以前只试「整段上文」
    /// 和「最后一个字」：整段上文模型不认识时得 0，反倒把负分抹平了（「今天我」碰巧正常、「我」不正常）。
    ///
    /// 「后缀 + 这个词」本身是模型里的一个词时（我 + 要 = 我要、不 + 知道 = 不知道），
    /// 语料分词时它们被并成了一个词，这个搭配从没被计过数，模型给的是「没见过」的负分，
    /// 还不如偶然见过几次的「我腰」「我悔」。这时按见过的常用搭配算，至少给 [`MERGED_PAIR_SCORE`]。
    ///
    /// 模型只认字，不知道读什么。「我不太」后面常接「会」，说的是 hui；打 kuai 时这份证据只能按
    /// 「会」有多常读 kuai 算，不然「会」就排到「快」前面了。比没见过的多出来的那部分才是证据，乘上
    /// 这种读音的占比（[`readings::Readings::share`]）；并成一个词的，看那个词里读什么（「出差」只读 chai）。
    fn word_lm_context_score(&self, context: &str, word: &str, pinyin: &str) -> f32 {
        let chars: Vec<char> = context.chars().collect();
        let own = self.readings.share(word, pinyin);
        // 模型不认识的单字是真的没人用（语料里几乎没有），和没见过的搭配一样算。模型不认识的词不一样，
        // 多半是语料以后才有的新词，扣分有下限（wordlm::OOV_FLOOR）；单字也照那样算的话，碰上后面很少
        // 接别的词的上文（小伙子），「藨」这样的字反倒比所有常用字扣得少，排到第一个
        let unused_char = word.chars().count() == 1 && self.lm.knows_word(word) == Some(false);
        let mut unseen: Option<f64> = None;
        let mut pair: Option<f64> = None;
        let mut merged: Option<f64> = None;
        let keep_max = |best: &mut Option<f64>, s: f64| *best = Some(best.map_or(s, |b| b.max(s)));
        for n in 1..=chars.len().min(4) {
            let tail = &chars[chars.len() - n..];
            let prev: String = tail.iter().collect();
            if self.lm.knows_word(&prev) == Some(true) {
                let none = self.lm.unseen_score(&prev).unwrap_or(0.0).min(0.0);
                keep_max(&mut unseen, none);
                keep_max(&mut pair, if unused_char { none } else { self.lm.score(Some(&prev), word) });
            }
            if self.lm.knows_word(&format!("{prev}{word}")) == Some(true) {
                keep_max(&mut merged, self.readings.joined(tail, word, pinyin).unwrap_or(own));
            }
        }
        let unseen = unseen.unwrap_or(0.0);
        let credit = |s: f64, share: f64| if s > unseen { unseen + (s - unseen) * share } else { s };
        let pair = pair.map(|s| credit(s, own));
        let merged = merged.map(|share| credit(MERGED_PAIR_SCORE, share));
        pair.into_iter().chain(merged).reduce(f64::max).unwrap_or(0.0) as f32
    }

    fn make_candidate(&self, path: BeamPath, best_score: f64, at_ms: u64, nnlm: f32) -> Candidate {
        let mut feature = self.make_feature(&path, best_score, at_ms);
        feature.head_word_nnlm = nnlm;
        feature.word_freq = path.word_freq;
        let rank_score = self.ranker.score(&feature) as f64;
        // 单个音节打全时只有一个字：句首 LM 分反映的是语料里谁常出现在句首，没有上下文时不该压过字频
        // （否则 he 会先出「何」），整个都不加。两个音节以上的整词句首分只加不扣、加也封顶，在束搜索里就算了
        // （beam_search 里的 only_boost）。
        // 只减基础模型的句首分：path.lm_score 里还有用户学过的搭配加成，学过的字要照样靠前。
        let single_word = path.words.len() == 1 && path.words[0].syllable_count == 1;
        // 接着前文打时句首分本来就没加（见 run_query 的 mid_sentence），不用再减
        let mid_sentence = !self.context().trim().is_empty();
        let score = if single_word && !mid_sentence {
            let start = self.lm.score(None, &path.words[0].text);
            // 拆开重算，句首分先在 LM 分里减掉，不在总分上「加了再减」：加了再减会留下最后一位的误差，
            // 词频一样的两个字（万象 can 的「傪」「掺」都是 998）分数就差这么一点，按分数排的地方用不上
            // 「分数一样按字面」，先后看误差；别处学了点东西（总词频变了）误差一变，两个字就对调了。
            // 束搜索里的分是 -词典代价 + 权重 × LM 分 - 纠错补全的罚分，照着打的单字罚分正好是 0。
            let lm_weight = self.config.beam.lm_weight;
            let penalty = lm_weight * path.lm_score - path.lexical_cost - path.score;
            lm_weight * (path.lm_score - start) - path.lexical_cost - penalty + rank_score
        } else {
            path.score + rank_score
        };
        Candidate {
            text: path.text,
            pinyin: path.pinyin,
            score,
            features: feature,
            words: path
                .words
                .into_iter()
                .map(|w| CandidateWord {
                    text: w.text,
                    pinyin: w.pinyin,
                    freq: w.freq,
                    known: w.known,
                })
                .collect(),
            consumed: 0,
        }
    }

    /// 排序分数里有多少是选词热度加的。
    fn heat_gain(&self, feature: &Feature) -> f64 {
        let unlearned = Feature {
            history_count: 0.0,
            history_use_count: 0.0,
            history_time_diff: 0.0,
            history_hot_val: 0.0,
            ..*feature
        };
        f64::from(self.ranker.score(feature) - self.ranker.score(&unlearned))
    }

    /// `map`（选词热度）里 `word` 按 `pinyin` 打出来的这种读音学到的；没学过的词不用去查读音。
    fn learned(&self, map: &HashMap<String, HistoryEntry>, word: &str, pinyin: &str) -> Option<HistoryEntry> {
        map.contains_key(word)
            .then(|| learn::entry_for_reading(map, word, &self.readings.of(word, pinyin)))
            .flatten()
    }

    fn make_feature(&self, path: &BeamPath, best_score: f64, at_ms: u64) -> Feature {
        // 历史：整句命中与末词命中都算。
        //
        // 排序用热度（30 天半衰期衰减后的次数，取 ln(1+热度)），见 [`learn`]。
        // 末词只算多字词，而且算一半：选过「种地」，「我想种地」也该靠前；
        // 选过「你」不能把所有以「你」结尾的整句都抬上来。
        // 都只看按这种读音学到的（[`learn::entry_for_reading`]）：用 he 选的「和」不算到 huo 的「和」上（#318）。
        let (history_hot_val, picked, history_count, history_time_diff) = self
            .history
            .read()
            .map(|history| {
                let heat = |e: Option<HistoryEntry>| e.map_or(0.0, |e| learn::decayed(e, at_ms));
                let exact = self.learned(&history, &path.text, &path.pinyin);
                let last = path.words.last().filter(|w| w.text != path.text);
                let tail = last.and_then(|w| self.learned(&history, &w.text, &w.pinyin));
                let word_tail = tail.filter(|_| last.is_some_and(|w| w.text.chars().count() >= 2));
                let hot = (1.0 + heat(exact) + 0.5 * heat(word_tail)).ln() as f32;
                let merged = match (exact, tail) {
                    (Some(a), Some(b)) if b.count > a.count => b,
                    (Some(a), _) => a,
                    (None, Some(b)) => b,
                    (None, None) => HistoryEntry {
                        count: 0.0,
                        last_used_ms: at_ms,
                    },
                };
                let seconds = at_ms.saturating_sub(merged.last_used_ms) as f64 / 1000.0;
                (hot, heat(exact) as f32, merged.count as f32, (1.0 + seconds).ln() as f32)
            })
            .unwrap_or_default();
        // 用户习惯权重只乘在选词热度上：排序特征、选过的词提前 / 顶替首选用的热度都跟着缩放；
        // 基础词频、语言模型、搭配不动。默认 1.0，和以前一个样。
        let history_weight = self.config.history_weight;
        let history_hot_val = history_hot_val * history_weight;
        let picked = picked * history_weight;
        let history_count = history_count * history_weight;
        let history_time_diff = history_time_diff * history_weight;

        // 上下文：用候选首词去查二元分。
        //
        // 取键要同时试「上一个词」和「上一个字」：词级 LM 用前者，
        // 字级 LM（例如从语料统计的字二元）用后者。中文上下文通常没有空格，
        // 只取 split_whitespace().last() 会把整段文本当成一个词，查不到任何 bigram。
        let (with_context, context_bigram_score) = self
            .context
            .read()
            .map(|context| {
                let context = context.trim();
                let Some(candidate) = path.words.first() else {
                    return (0.0, 0.0);
                };
                if context.is_empty() {
                    return (0.0, 0.0);
                }
                if self.lm.knows_word(&candidate.text).is_some() {
                    let score = self.word_lm_context_score(context, &candidate.text, &candidate.pinyin);
                    return (1.0, score);
                }
                let mut best: Option<f32> = None;
                let mut consider = |prev: &str| {
                    if prev.is_empty() {
                        return;
                    }
                    let score = self.lm.score(Some(prev), &candidate.text) as f32;
                    best = Some(best.map_or(score, |b: f32| b.max(score)));
                };
                if let Some(word) = context.split_whitespace().last() {
                    consider(word);
                }
                let mut buf = [0u8; 4];
                if let Some(ch) = context.chars().last() {
                    consider(ch.encode_utf8(&mut buf));
                }
                (1.0, best.unwrap_or(0.0))
            })
            .unwrap_or((0.0, 0.0));

        Feature {
            kind: if path.words.len() <= 1 { 0.0 } else { 1.0 },
            prob: (path.score - best_score).exp().clamp(0.0, 1.0) as f32,
            coverage_score: path.coverage,
            lm_score_with_previous_txt: path.lm_score as f32,
            full_jianpin: if path.jianpin { 1.0 } else { 0.0 },
            ltr_valid: if self.ranker.has_ltr() { 1.0 } else { 0.0 },
            history_count,
            // 这个候选本身（整个文本）被选过的热度，不含末词命中
            history_use_count: picked,
            history_time_diff,
            history_hot_val,
            with_context,
            context_bigram_score,
            typo_count: path.typos as f32,
            prefix_completion: (path.completion as f32).min(3.0),
            typo: if path.typos > 0 { 1.0 } else { 0.0 },
            // 用户词等特征还没有数据源，保持 0；NNLM 在 make_candidate 里填。
            ..Feature::default()
        }
    }
}

/// 输入正好是一个完整音节（xian、ji、zhe）时：本音节的字排在补全出来的字（想、就、真）前面，
/// 纠错出来的（gei → 被、飞；si → 是，漏按 h）再往后。
///
/// 补全每个字母只罚 1.4 左右，高频字补全以后常常比本音节的字分还高；已经打全的音节，
/// 用户要的是这个音节的字。多音节输入、没打全的音节不动。
fn exact_syllable_first(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let exact = |c: &Candidate| c.features.typo_count == 0.0 && c.features.prefix_completion == 0.0;
    let one_syllable = candidates
        .iter()
        .any(|c| exact(c) && c.words.len() == 1 && c.words[0].known && !c.pinyin.contains(' '));
    if !one_syllable {
        return candidates;
    }
    let (mut out, rest): (Vec<Candidate>, Vec<Candidate>) = candidates.into_iter().partition(exact);
    lift_split_word(&mut out);
    // 补全的在前、纠错的在后，各自按分数
    let (completions, typos): (Vec<Candidate>, Vec<Candidate>) =
        rest.into_iter().partition(|c| c.features.typo_count == 0.0);
    // 分数也压到前面的下面，后面按分数合并、排序的地方不会再把它们换上来
    for c in completions.into_iter().chain(typos) {
        let floor = out.last().map_or(0.0, |last| last.score);
        out.push(Candidate {
            score: c.score.min(floor - 1e-3),
            ..c
        });
    }
    out
}

/// 一个音节也能切成两个音节的整词（xian → 西安）：分数和第一名差得不多时，至少排到第 [`SPLIT_WORD_SLOT`] 位。
/// 单字太多，按分数它常常排在十几位以后，第一页看不到。
fn lift_split_word(exact: &mut Vec<Candidate>) {
    let Some(top) = exact.first().map(|c| c.score) else {
        return;
    };
    let found = exact.iter().position(|c| {
        c.words.len() == 1 && c.pinyin.contains(' ') && top - c.score <= SPLIT_WORD_MARGIN
    });
    let Some(at) = found.filter(|&at| at > SPLIT_WORD_SLOT) else {
        return;
    };
    let mut word = exact.remove(at);
    // 分数夹在前后两个之间，后面再按分数排也不会变
    let (above, below) = (exact[SPLIT_WORD_SLOT - 1].score, exact[SPLIT_WORD_SLOT].score);
    word.score = (above + below) / 2.0;
    exact.insert(SPLIT_WORD_SLOT, word);
}

/// [`lift_split_word`]：最多和第一名差多少（自然对数）。实测 xian 的「西安」差 3.0，
/// 别的音节能切出来的整词（提案、彼岸、立案、堤岸）差 4 以上，不抬。
const SPLIT_WORD_MARGIN: f64 = 3.5;
/// [`lift_split_word`]：抬到第几位（从 0 数，4 是第五个）。
const SPLIT_WORD_SLOT: usize = 4;

/// 第 k 个字母之后在原始串里的字节位置（跳过紧随其后的隔音符）。
fn letters_to_bytes(raw: &str, letters: usize) -> usize {
    let bytes = raw.as_bytes();
    let mut seen = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() && seen < letters {
        if bytes[idx].is_ascii_alphabetic() {
            seen += 1;
        }
        idx += 1;
    }
    while idx < bytes.len() && bytes[idx] == b'\'' {
        idx += 1;
    }
    idx
}

/// 把句首词候选并入整句候选。
///
/// 整句是一个词时（shijie -> 世界）句首词放在最后；整句由多个词拼成时
/// （长句）第二名往后的整句只是小改动，价值不如句首词，所以句首词紧跟第一名。
/// 词频低于这个数的词不受「精确优先」保护（rime-ice 里约排在 20 万名以后，多是生僻或凑出来的条目）。
const EXACT_PROTECT_MIN_FREQ: f64 = 1000.0;
/// 没有上文时，照着打的整词（两个音节以上、够常用、不是补全或纠错出来的）的句首分最多加这么多，扣的不扣（[`beam::beam_search`]）。
/// 模糊音兜底的词不封顶，见 [`Engine::fuzzy_fallback`]。
/// 乘上语言模型的权重（0.85）大约抵得过 1.5 倍的词频：两个词差不多常用时，常放在句首的排前面（`xian` 的「西安」+0.44、
/// `zyaq` 的「注意安全」）；差得多时还是常用的排前面。不封顶时 `shida` 先出「是哒」（+1.78，「十大」的词频是它的 4.5 倍），
/// `ershi` 先出「二是」、`yinxiang` 先出「音响」。没有上文多半不在句首，加分也只能当一半可能。
const SENTENCE_START_BOOST_CAP: f64 = 0.5;
/// 整个输入是一个词、音节数到这个数时，「精确优先」不看词频，几个词拼出来的候选也排它后面。
const EXACT_LONG_SYLLABLES: usize = 3;
/// 上面这条规则要的最低词频：只有个位数词频的条目（赤锦腕 1、大李窑 3）多是人名地名，
/// 撞上常用词拼出来的整句（吃 | 今晚、搭理 | 要）时不该抢第一；它们照样在第一页的同音词里。
/// 占位词频是 100，手工补的冷门词（发一版 65）也在这条线以上。
const EXACT_LONG_MIN_FREQ: f64 = 10.0;
/// 没有上文时，输入至少这么多个音节才用字级神经语言模型重排（有上文时都用）。
/// scripts/eval.sh 实测（WowType 自己的 nnlm.bin，权重 0.5）：门槛 0 时日常整句 +2.2、上文 +4.9，
/// 但常用词 -3.5、简拼 -6.7、截断 -8.7；门槛 4 时冷门词还掉 1.6；门槛 5 时单独打词的各组和不带模型时一样，
/// 日常整句 90.6% -> 94.2%、上文 89.1% -> 94.0%。
const NNLM_MIN_SYLLABLES: usize = 5;
/// 神经语言模型特征最低到多少（自然对数），免得一条特别离谱的把分数拉得太开。
const NNLM_FLOOR: f64 = 20.0;
/// 字级模型不认识的字（字表外的字共用一个 `<unk>`）单独成词时，另加的 log 概率：ln P(这个字 | 不认识的字)。
///
/// 字表是训练语料里最常见的 7000 个字，剩下的一万多个字训练时都换成了 `<unk>`，模型给的是「下一个是某个
/// 不认识的字」的概率，几千个字共用。拿它直接当「下一个是这个字」，冷僻字就比常用但搭配少见的字顺：
/// 接着「信用卡还款」打 ri，`<unk>` 是 −6.0、「日」是 −9.5，万象词库里「鈤驲囸釰」全排在「日」前面；
/// 「赶紧回」后面的「丨」（−8.5）比「滚」（−14.9，回滚在语料里少）顺，整句成了「赶紧回丨」。
/// −8.6 是训练语料里这些字的熵（困惑度约 5600）：平均一个不认识的字占 `<unk>` 的这么多。
///
/// 只管单独成词的字：多字词里的（偌大、纰漏、杀手锏、徜徉）是哪个字由词库定了，模型说「这儿是个冷僻字」
/// 正好对上，再扣就把用得对的词挤下去了（试过不分单字多字都扣，自己写的 18 句里第一个对的 8 句只剩 2 句）。
const NNLM_UNKNOWN_CHAR: f64 = -8.6;

/// 读音不到这个字最常用读音的这么多倍，算「平时不这么读」（[`Engine::rare_reading_not_first`]）：
/// 和 huo、会 kuai、了 liao、还 huan、着 zhao 都在下面；重 chong、行 hang、长 chang、乐 yue 在上面，不受限制。
const RARE_READING: f64 = 0.1;

/// 再冷僻的读音也按最常用读音的千分之一算（词库里有的记成 0）。
const READING_SHARE_FLOOR: f64 = 1e-3;
/// 一次重排最多让神经语言模型算多少个字（几条路径按公共前缀合并后数），给每键的开销定个上限（约 0.1 ms 一个字）。
/// 实测日常整句逐键打（tools/eval/daily.tsv 的 138 句、3114 键）一次最多 59 个字、平均 20 个，
/// 上限 24 时排序评测也一样；只有特别长、几条路径又各说各的输入会被截。
const NNLM_MAX_CHARS: usize = 64;

/// [`Engine::nnlm_scores`] 要让模型打分的路径：按束搜索分数从高到低最多 `limit` 条，
/// 要算的字数（几条路径按公共前缀合并后数，同一前缀模型只算一次）到 [`NNLM_MAX_CHARS`] 为止，
/// 至少两条才有得比。返回的是 `order` 的前几个。
fn nnlm_picks(paths: &[BeamPath], order: &[usize], limit: usize) -> Vec<usize> {
    let mut picked: Vec<usize> = Vec::with_capacity(limit);
    let mut texts: Vec<Vec<char>> = Vec::with_capacity(limit);
    let mut chars = 0usize;
    for &i in order.iter().take(limit) {
        let text: Vec<char> = paths[i].text.chars().collect();
        let shared = texts
            .iter()
            .map(|t| t.iter().zip(&text).take_while(|(a, b)| a == b).count())
            .max()
            .unwrap_or(0);
        let cost = text.len() - shared;
        if picked.len() >= 2 && chars + cost > NNLM_MAX_CHARS {
            break;
        }
        chars += cost;
        picked.push(i);
        texts.push(text);
    }
    picked
}

/// [`Engine::nnlm_scores`] 要让模型打分的路径，`order` 是按束搜索分数从高到低排好的下标：没纠错的路径按 [`nnlm_picks`]
/// 挑，纠错出来的另外再挑一批跟在后面，两边不抢名额（纠错开不开，没纠错的挑出来都一样）。返回挑出来的，和其中
/// 前几条是没纠错的；第一条是没纠错的里束搜索分数最高的。一条没纠错的都没有时（字母读不通），全当没纠错的挑。
fn nnlm_targets(paths: &[BeamPath], order: &[usize], limit: usize) -> (Vec<usize>, usize) {
    let (plain, corrected): (Vec<usize>, Vec<usize>) =
        order.iter().partition(|&&i| paths[i].typos == 0);
    let (plain, corrected) = if plain.is_empty() {
        (corrected, Vec::new())
    } else {
        (plain, corrected)
    };
    let mut picked = nnlm_picks(paths, &plain, limit);
    picked.extend(other_segmentation(paths, &plain, &picked));
    let plain_picked = picked.len();
    picked.extend(nnlm_picks(paths, &corrected, limit));
    (picked, plain_picked)
}

/// [`nnlm_targets`]：挑出来让模型打分的路径之外，再加一条音节切法和它们都不一样的、分数最高的
/// （`qiebuhuifei` 挑出来的 8 条全是「且、切、窃……不会飞」，qi e bu hui fei 的「企鹅不会飞」排第十一）。
/// 没让模型打分的路径记的是「比算过的最差还低 2」，模型没看过它，就当它是最差的那一档，
/// 第一页多留的另一种切法（[`ALT_SEGMENTATION_MARGIN`]）也就够不着了。只挑照着打全了的（不纠错、不补全、不是简拼、每个词都认识）。
/// 这一条不算在 [`NNLM_MAX_CHARS`] 里，最多多算一条路径的字（逐键延迟见 docs/ENGINE.md「另一种切法」）。
fn other_segmentation(paths: &[BeamPath], order: &[usize], picked: &[usize]) -> Option<usize> {
    let typed = |p: &BeamPath| {
        p.typos == 0
            && p.completion == 0
            && !p.jianpin
            && p.words.iter().all(|w| w.known && w.abbrev == 0 && !w.jianpin && w.completion == 0)
    };
    let seen: Vec<&str> = picked.iter().map(|&i| paths[i].pinyin.as_str()).collect();
    order
        .iter()
        .copied()
        .find(|&i| !picked.contains(&i) && typed(&paths[i]) && !seen.contains(&paths[i].pinyin.as_str()))
}

/// 这条路径是不是「照着打的字母读」：每个词词库里都有，只打了声母、补全出来的音节只在最后一个词里
/// （还没打完的那个音节）。是的话返回它纠了几处错，不是返回 None。
///
/// 中间夹着只打了声母的音节的（zh r ge、shen m r）不算：那多半是按错键以后硬解出来的。
fn typed_reading_typos(path: &BeamPath) -> Option<usize> {
    let (last, head) = path.words.split_last()?;
    let solid = |w: &BeamWord| w.known && !w.text.is_empty();
    if !head
        .iter()
        .all(|w| solid(w) && w.abbrev == 0 && w.completion == 0 && !w.jianpin)
    {
        return None;
    }
    if !solid(last) || last.abbrev > 1 || (last.abbrev == 1 && !last.ends_abbrev) {
        return None;
    }
    Some(path.typos)
}

/// 照着字母读得通时，学来的加分（选词热度、搭配）只用来在纠错候选之间排先后，不帮它们越过照着打的。
///
/// 常选「我」，说明「我」常用，说明不了这次的 l 是按错的。可是热度的加分没有上限（选过五次 +5.4，几十次 +12），
/// 纠一处错一共才扣十来分：用上几天，常用字词的热度就把「按错了键」的罚分全抵掉了。`wol` 第一个成了「我」、
/// `zhongb` 成了「中」（最后一个字母当成多按的吞掉），`shul` 成了「说」，而这些都只是下一个音节刚打了个声母。
/// 照日常句子学一遍以后，第一名是纠错出来的前缀从 47 个变成 247 个（雾凇，逐键 2.4 万个前缀）。
///
/// 所以和纠错更少的读法比的时候，不算学来的加分：一组纠错处数一样的候选，最高只能排到「不算加分时最好的那条」的位置，
/// 组里谁常用谁在前。要让的只有像样的读法：全拼照着字母读（[`typed_reading_typos`]，末音节可以没打完），
/// 而且不是几个单字硬凑的。只能拿声母硬解（`jnbu` 的「叫 | 你不」）、单字硬凑（`zia` 的「自 | 啊」）时，
/// 多半真是按错了，加分照旧：学过的词按错一个键，靠它才排得到前面。
/// `typed[i]`、`learned[i]` 是第 i 个候选的 [`typed_reading_typos`]、学来的加分（不是纠错的是 0）。
fn learning_never_excuses_typos(candidates: &mut [Candidate], typed: &[Option<usize>], learned: &[f64]) {
    let forced = |c: &Candidate| {
        c.words.len() >= 2 && c.words.iter().all(|w| w.pinyin.split_whitespace().count() == 1)
    };
    let fewest = candidates
        .iter()
        .zip(typed)
        .filter(|(c, _)| !forced(c))
        .filter_map(|(_, t)| *t)
        .min();
    let Some(fewest) = fewest else { return };
    let typos = |c: &Candidate| c.features.typo_count as usize;
    // 纠错处数 -> 不算学来的加分时，这一组最好的分数；种类很少
    let mut caps: Vec<(usize, f64)> = Vec::new();
    for (c, gain) in candidates.iter().zip(learned).filter(|(c, _)| typos(c) > fewest) {
        let bare = c.score - gain;
        match caps.iter_mut().find(|(t, _)| *t == typos(c)) {
            Some((_, cap)) => *cap = cap.max(bare),
            None => caps.push((typos(c), bare)),
        }
    }
    let cap_of = |c: &Candidate| caps.iter().find(|(t, _)| *t == typos(c)).map(|(_, cap)| *cap);
    let mut over: Vec<usize> = (0..candidates.len())
        .filter(|&i| cap_of(&candidates[i]).is_some_and(|cap| candidates[i].score > cap))
        .collect();
    // 超过的都压到这个位置上，它们之间保持原来的先后
    over.sort_by(|&a, &b| candidates[a].score.total_cmp(&candidates[b].score));
    for (step, i) in over.into_iter().enumerate() {
        if let Some(cap) = cap_of(&candidates[i]) {
            candidates[i].score = cap + 1e-6 * (step + 1) as f64;
        }
    }
}

/// 纠错多的候选不能排到纠错少的「照着打的字母读」的候选前面。
///
/// 最常见的是一处都不用纠：`cehaohou` 每个音节都打对了，就该出「测好后」；把 c 当成按错的 d
/// 得到的「的好后」「得好后」只能排在后面。纠错的罚分是固定的，「的」「得」这种字的词频、
/// 神经语言模型给的分却可以高出很多，光靠分数拦不住（接着「我本地」打 `cehao` 第一个是「的好」，
/// 「测好」和 `ce` 的单字整个不见了）。所以这里不比分数，直接按纠错处数压。
///
/// 同理，只需要纠一处就读得通时（`cehaohoi`），纠两处的不能排到它前面。
///
/// 只和音节数不比它多的读法比：`jintiam` 照字母读是 jin | ti | a | m 四个音节，纠一处的
/// 「今天」两个音节就读完了，纠错把输入解释得更省，不压。
/// `typed[i]` 是 [`typed_reading_typos`] 对第 i 条路径的结果。
fn typed_reading_first(candidates: &mut [Candidate], typed: &[Option<usize>]) {
    let syllables = |c: &Candidate| c.pinyin.split_whitespace().count();
    // (纠错处数, 音节数) -> 这样的「照着读」的候选里最高的分数；种类很少
    let mut readings: Vec<(usize, usize, f64)> = Vec::new();
    for (c, t) in candidates.iter().zip(typed) {
        let Some(typos) = *t else { continue };
        let n = syllables(c);
        match readings.iter_mut().find(|r| r.0 == typos && r.1 == n) {
            Some(r) => r.2 = r.2.max(c.score),
            None => readings.push((typos, n, c.score)),
        }
    }
    if readings.is_empty() {
        return;
    }
    for c in candidates.iter_mut() {
        let typos = c.features.typo_count as usize;
        if typos == 0 {
            continue;
        }
        let n = syllables(c);
        let best = readings
            .iter()
            .filter(|r| r.0 < typos && r.1 <= n)
            .map(|r| r.2)
            .fold(f64::NEG_INFINITY, f64::max);
        if best.is_finite() && c.score >= best {
            c.score = best - 1e-3;
        }
    }
}

/// 一条路径里单独成词、字级模型又不认识的字有几个（见 [`NNLM_UNKNOWN_CHAR`]）。
fn unknown_single_chars(model: &nnlm::Nnlm, path: &BeamPath) -> usize {
    path.words
        .iter()
        .filter(|w| {
            let mut chars = w.text.chars();
            matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace() && !model.knows(c))
        })
        .count()
}

/// 一条路径里「不实在」的音节数：只打了声母的音节，加上纠错出来的、词库不认识的词的全部音节。
/// [`Engine::nnlm_scores`] 用它跳过乱按出来的长输入。
fn weak_syllables(path: &BeamPath) -> usize {
    path.words
        .iter()
        .map(|w| {
            if w.typos > 0 || !w.known {
                w.pinyin.split_whitespace().count().max(1)
            } else {
                w.abbrev
            }
        })
        .sum()
}

/// 拼音打全了、而且正好是一个实在的词时，这个词必须排第一。
///
/// 补全和纠错的分数里带着词频，高频词补出来以后可能比用户打全了的低频词还高：
/// `zhongdi` 会出「重点」（zhong dian）而不是「种地」，`ka` 出「看」，`beiji` 出「北京」。
/// 用户按空格上屏的是第一个——打到一半时补全排第二只是多按一个键，
/// 打全了却被换成别的词就是打错字。所以排在这个词前面的补全/纠错候选都挪到它后面。
///
/// 同理，整个输入就是一个词时，几个单字硬凑出来的候选（`shidan` 拆成「是 | 但」）
/// 也不该压过它（「实弹」）。
///
/// 「实在的词」：精确匹配（不靠纠错和补全）、要么整个输入是一个词，要么最后一个词
/// 至少两个字（这时只和「前面的词一样、只有最后一个词不同」的候选比）；每个词的词频不低于 [`EXACT_PROTECT_MIN_FREQ`]，或者是用户选过的。
/// 最后是个单字的精确结果（`zhonggu` 拆成「中 | 骨」）不算，用户多半还没打完，
/// 补全照常可以排第一。
fn protect_exact_input(candidates: &mut Vec<Candidate>) {
    let multi = |w: &CandidateWord| w.pinyin.split_whitespace().count() >= 2;
    // 模糊音兜底的词不是照着打的（jiesu 的「结束」是 jie shu）：当了锚点的话下面一个都不挪，
    // 补全出来的「结算」就一直压在打全了的「借宿」前面
    let is_exact = |c: &Candidate| {
        c.features.coverage_score >= 1.0
            && c.features.typo_count == 0.0
            && c.features.prefix_completion == 0.0
            && !c.features.fuzzy
            && !c.words.is_empty()
            && c.words.iter().all(|w| w.known)
    };
    // 三个音节以上、整个输入正好是词库里的一个词：读音这么长还能对上，同音的词库词平均不到两个，
    // 不看词频也算实在的词（前后端、启动器、候选词在 rime-ice 里都只有占位的词频）
    // 切法得是最自然的那种：有个音节更少、够常用的精确整词时（jieran 的「截然」jie ran），
    // 换一种切法才对得上的长词（己二胺 ji er an）不算
    let fewest = fewest_exact_syllables(candidates);
    let long_enough = |c: &Candidate, freq: Option<f64>| {
        let syllables = c.pinyin.split_whitespace().count();
        freq.is_some_and(|f| f >= EXACT_LONG_MIN_FREQ)
            && syllables >= EXACT_LONG_SYLLABLES
            && fewest.is_none_or(|n| syllables <= n)
    };
    let long_single = |c: &Candidate| c.words.len() == 1 && long_enough(c, Some(c.words[0].freq));
    // 束搜索把长词拼成了几个词（我们 | 一 | 到、另一个 | 图），字连起来就是词库里这个读音的词（`BeamPath::word_freq`）：
    // 没有单个的长词时它也算。以前只认单个整词，它要和别的整句只差最后一个字、被 compose_candidates 去掉，
    // 再当同音词补回来才排到拼凑的整句前面；不差最后一个字（我们 | 移 | 到）就按分数排在后面。
    // 有单个的长词时照旧只认单个的：tongziji 拼出来的「同自己」（万象 680）不能挡在「童子鸡」（756）前面。
    // 只打了首字母的不算：busf 拼出来的「不 | 守法」字连起来也是词（雾凇 655），算的话就排到了「不舒服」前面
    let by_long_composition = !candidates.iter().any(|c| is_exact(c) && long_single(c));
    let long_word = |c: &Candidate| {
        long_single(c)
            || (by_long_composition
                && c.words.len() > 1
                && c.features.full_jianpin == 0.0
                && long_enough(c, c.features.word_freq))
    };
    let solid_word = |c: &Candidate| {
        is_exact(c)
            && (c.words.len() == 1 || c.words.last().map(multi).unwrap_or(false))
            && (c.features.history_count > 0.0
                || long_word(c)
                || c.words.iter().all(|w| w.freq >= EXACT_PROTECT_MIN_FREQ))
    };
    // 几个词拼的、字连起来照这个读音就是够常用的词（[`is_word_composition`]：xinxia 的「新 | 下」）就是这个词。
    // 以前它常和补全出来的词（新鲜）只差最后一个字，被 compose_candidates 去掉、再当同音词「新下」补回来才是整词；
    // 补全不能再这样挤掉打全了的整句以后，它留在原位，没有别的实在的词时得拿它当锚点，硬凑的「心 | 下」才让到它后面。
    // 有的话照旧（zidao 的「自导」）：拼的「自 | 到」比它少见，让到它后面（[`yields_to_word`]）。只打了首字母的不算
    let by_composition = !candidates.iter().any(solid_word);
    let solid = |c: &Candidate| {
        solid_word(c)
            || (by_composition && is_exact(c) && is_word_composition(c) && c.features.full_jianpin == 0.0)
    };
    // 长的整词先提到拼出来的整句前面：fayiban 里 法 | 一般 本身也算「实在的」（最后一个词两个字），
    // 下面按第一个实在的候选当锚点时轮不到「发一版」。用户选过的整句不动
    // 只压过读音完全一样的拼凑（启动 | 其 = qi dong qi）；分数只抬到刚好高过它，后面的不动
    // （整段压成等差会让 compose_candidates 按分差去掉硬凑整句的判断失效）
    if let Some(word_at) = candidates.iter().position(|c| is_exact(c) && long_word(c)) {
        let stitched = candidates[..word_at].iter().position(|c| {
            yields_to_word(c, &candidates[word_at])
                && c.features.history_use_count == 0.0
                && same_syllables(c, &candidates[word_at])
        });
        if let Some(at) = stitched {
            let mut word = candidates.remove(word_at);
            word.score = word.score.max(candidates[at].score + 1e-3);
            candidates.insert(at, word);
            for i in 1..candidates.len() {
                if candidates[i].score > candidates[i - 1].score {
                    candidates[i].score = candidates[i - 1].score - 1e-3;
                }
            }
        }
    }
    let Some(anchor) = candidates.iter().position(solid) else {
        return;
    };
    if anchor == 0 {
        return;
    }
    let whole_word = candidates[anchor].words.len() == 1 || by_composition;
    let anchor_word = candidates[anchor].clone();
    let long_anchor = long_word(&candidates[anchor]);
    // 锚点只打了首字母（aa 的「嗷嗷」）：字母全对得上的拼凑（啊 | 啊）不比它差，不让，按分数比
    let abbreviated = candidates[anchor].features.full_jianpin > 0.0;
    let anchor_pinyin = candidates[anchor].pinyin.clone();
    // 精确结果是几个词拼的（我在 | 种地）时，只管开头一样、只是后面换了词的拼凑结果
    // （我 | 在重点）；一个整词盖住全部输入的（从善如流 vs 从善 | 入理）是更强的证据，不动
    let head_text: String = {
        let words = &candidates[anchor].words;
        words[..words.len() - 1]
            .iter()
            .map(|w| w.text.as_str())
            .collect()
    };
    // 字正好就是开头那几个字的（新模型 vs 新 | 模型 | 你给）不算：它没有词顶替锚点的最后一个词，是把那几个字母并进了
    // 前一个词（xinmoxnig 的 xnig 当成打反了的 xing），不是同一个开头换了最后一个词。以前它挪到锚点后面，
    // 把 x、g 当简拼的「新模型你给」压着纠一处错的「新模型」，第一个成了「辛模型」
    let same_head = |c: &Candidate| {
        whole_word
            || (c.words.len() >= 2 && c.text.starts_with(&head_text) && c.text.len() > head_text.len())
    };
    let yields = |c: &Candidate| {
        let corrected = c.features.typo_count > 0.0 || c.features.prefix_completion > 0.0;
        // 长的整词前面，几个词拼出来的都让位（启动 | 其、前后 | 断）；短的整词只压过全是单字拼的
        (corrected && same_head(c))
            || (whole_word
                && yields_to_word(c, &anchor_word)
                && !(abbreviated && is_typed_reading(c))
                && ((long_anchor && c.pinyin.split_whitespace().eq(anchor_pinyin.split_whitespace()))
                    || !c.words.iter().any(multi)))
    };
    if !candidates[..anchor].iter().any(yields) {
        return;
    }
    let mut ahead = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < anchor && yields(&c) {
            ahead.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = keep
        .iter()
        .position(solid)
        .map(|i| i + 1)
        .unwrap_or(keep.len());
    keep.splice(at..at, ahead);
    // 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变
    for i in 1..keep.len() {
        if keep[i].score >= keep[i - 1].score {
            keep[i].score = keep[i - 1].score - 1e-3;
        }
    }
    *candidates = keep;
}

/// 纠错出来的候选不排在第一个照着打的读法（不纠错、每个词词库里都有、不是简拼、不是模糊音兜底）前面，
/// 除非它用的音节更少（`jintiam` 的「今天」）。用户的原话：纠错应该是「添加可疑的候选词，而不是替代原候选词」。
///
/// 模糊音兜底的词不在这里管：`penyou` 出「朋友」、`shengme` 出「什么」排第一是回归集定死的。
///
/// [`typed_reading_first`] 在束搜索的结果上按分数压过一次，但后面按位置挪候选的步骤会把它绕过去：
/// `sheihaiyo` 里压纠错词「谁还要」用的基准是补全出来的「谁还有」（yo → you），[`protect_exact_input`]
/// 接着把补全的整句挪到「谁嗨哟」后面，「谁还要」就又成了第一个。这里按位置再拦一次，
/// 不管前面谁动过顺序。只挪第一个照着打的读法前面的。
fn typos_after_typed(candidates: &mut Vec<Candidate>) {
    if yield_to_typed(candidates, is_typed_reading, |c| c.features.typo_count > 0.0) {
        make_scores_monotonic(candidates);
    }
}

/// 纠错的候选（`correction`）让到照着打的读法（`typed`）后面，返回有没有挪动。[`typos_after_typed`]、
/// [`settle_corrections`] 共用。
///
/// 一个纠错候选要让位，当且仅当列表里有一个音节数不比它多的照着打的读法、而它排在所有这样的读法前面；
/// 让到第一个这样的读法后面。以前只和**第一个**照着打的读法比音节数：`chaikaibaozhua` 排在前面的照着打的读法是
/// 五个音节的「拆开抱住啊」（bao zhu a），四个音节的纠错词「拆开爆炸」（zhua 当成 zha）就算「音节更少」不用让，
/// 可是照着打本来也能读成四个音节（bao zhua），只是那条读法排在后面。
/// 音节确实更少的（`jintiam` 的「今天」两个音节，照着打至少三个）照旧不让。
fn yield_to_typed(
    candidates: &mut Vec<Candidate>,
    typed: impl Fn(&Candidate) -> bool,
    correction: impl Fn(&Candidate) -> bool,
) -> bool {
    let syllables = |c: &Candidate| c.pinyin.split_whitespace().count();
    let Some(fewest) = candidates.iter().filter(|c| typed(c)).map(syllables).min() else {
        return false;
    };
    // 到目前为止见过的照着打的读法里最少的音节数
    let mut seen = usize::MAX;
    let needs_move = candidates.iter().any(|c| {
        if typed(c) {
            seen = seen.min(syllables(c));
            false
        } else {
            correction(c) && syllables(c) >= fewest && syllables(c) < seen
        }
    });
    if !needs_move {
        return false;
    }
    let mut out: Vec<Candidate> = Vec::with_capacity(candidates.len());
    let mut held: Vec<Candidate> = Vec::new();
    let mut seen = usize::MAX;
    for c in candidates.drain(..) {
        if typed(&c) {
            let n = syllables(&c);
            seen = seen.min(n);
            out.push(c);
            // 这个读法的音节不比它们多：等它的纠错候选接在它后面，先后不变
            let (release, keep): (Vec<Candidate>, Vec<Candidate>) =
                held.into_iter().partition(|h| syllables(h) >= n);
            out.extend(release);
            held = keep;
        } else if correction(&c) && syllables(&c) >= fewest && syllables(&c) < seen {
            held.push(c);
        } else {
            out.push(c);
        }
    }
    out.extend(held);
    *candidates = out;
    true
}

/// 「照着打的读法」：不纠错、不是简拼、不是模糊音兜底，每个词词库里都有。末音节补全出来的也算
/// （`nish` 的「你说」：字母一个没改，只是还没打完）。[`typos_after_typed`]、[`settle_corrections`] 用同一个定义。
fn is_typed_reading(c: &Candidate) -> bool {
    !is_raw_candidate(c)
        && c.features.typo_count == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
        && !c.words.is_empty()
        && c.words.iter().all(|w| w.known)
}

/// 照着打的读法读得通时，纠错出来的候选最多这么多个能排在照着打的候选前面，见 [`settle_corrections`]。
/// librime 的做法是一次最多出 4 个纠错候选（`max_corrections_`）。
const TYPO_QUOTA: usize = 3;

/// [`Engine::tail_initials`] 找到的、最后几个字母当首字母的读法，由 [`add_tail_initials`] 在管线最后加进去。
#[derive(Default)]
struct TailInitials {
    /// 和照着打的第一名差不到 [`TAIL_NEAR_GAP`]、是词库里的词、又比它常用：放在照着打的第一名后面
    near: Vec<Candidate>,
    /// 差得多的、词库里有的词（最常用的 [`TAIL_FAR_MAX`] 个，常用的在前）：放在第一页（[`TAIL_FAR_AT`] 个）后面、
    /// 比它常用的整串候选后面
    far: Vec<Candidate>,
}

impl TailInitials {
    fn is_empty(&self) -> bool {
        self.near.is_empty() && self.far.is_empty()
    }
}

/// 最后几个字母当首字母的读法比照着打的第一名差不到这么多（自然对数）、是词库里的词、又比它常用，才放在它后面（第二位）。
/// 实测（雾凇，没带模型）：`xinxiaq` 的「信息安全」比「新 | 下去」还高 1.8，`dangag` 的「档案馆」高 0.6，`diec` 的「第二次」差 2.3，
/// `bangy` 的「半个月」差 4.0（最后一个字只打声母的补全最多按缺两个字母扣以后，雾凇照着打的第一名成了比它常用的「榜样」，
/// 它就不往前放了），`shejifa` 的「设计方案」差 4.8，`jishufa` 的「技术方案」差 5.1；打一半的词差得多：
/// `jianb` 的「嘉娜宝」差 6.6，`shangd` 的「闪光灯」差 8.5，`bush` 的「不是很」差 10.7，`wode` 的「我的儿」差 13.2，
/// `yingga` 的「硬刚啊」差 18.2。
const TAIL_NEAR_GAP: f64 = 6.5;

/// 放在照着打的第一名后面的最多几个。
const TAIL_NEAR_MAX: usize = 2;

/// 差得多的整词（`baozh` 的「包装盒」比「抱着」差 9.2，`shangd` 的「闪光灯」）放在第几个以后：第一页
/// （评测按 9 个一页算）不动，常用词总还在候选里。从这里往后排在比它常用的整串候选后面，见 [`add_tail_initials`]。
const TAIL_FAR_AT: usize = 9;

/// 第一页后面最多加几个差得多的词（按词频挑）。
const TAIL_FAR_MAX: usize = 3;

/// 管线最后几步之一：把 [`Engine::tail_initials`] 找到的读法加进候选，原来的候选先后不动，第一个照样是第一个。
///
/// 和纠错一样只「加」：全拼读得通的时候，用户多半就是照着全拼打的（`shangd` 是还没打完的「上的」，
/// `wode` 是「我的」），把最后两个字母拆成两个字的首字母只是另一种可能。和照着打的第一名分数差不多的
/// （`shejifa` 的「设计方案」、`xinxiaq` 的「信息安全」）、是词库里的词、又比它常用的，排在照着打的第一名后面；
/// 别的、词库里有的词挑最常用的几个放到第一页后面，几个词拼的不加。和已有的候选同字的不加。
///
/// 差得多的放在第一页后面、所有比它常用的整串候选后面：不让比它常用的往后挪。以前一律放在第二页开头，
/// 前面打全、最后一个字打首字母的两字词（`baoz` 保证、`guoz` 国债）翻到第二页，开头先是「把欧洲」「古欧洲」
/// 这种按 ba o z 拼出来的词，常用的词往后挤了一到三位；插在「第一个比它少见的」前面也不行，`kangh` 的「钪和」
/// 很少见，排在它后面的「抗衡」照样被挤。
fn add_tail_initials(candidates: &mut Vec<Candidate>, tail: TailInitials, total: usize, max: usize) {
    let fresh = |c: &Candidate, list: &[Candidate]| !list.iter().any(|r| r.text == c.text);
    let first_typed = candidates
        .iter()
        .position(|c| c.consumed >= total && is_typed_reading(c));
    let mut at = first_typed.map_or(1, |i| i + 1).min(candidates.len());
    for mut c in tail.near {
        if fresh(&c, candidates) {
            c.consumed = total;
            c.score = candidates.get(at.wrapping_sub(1)).map_or(c.score, |p| p.score);
            candidates.insert(at, c);
            at += 1;
        }
    }
    let far = tail.far.len();
    // 下一个差得多的词最早放在哪：前一个加进去的后面，几个之间常用的在前
    let mut after = at.max(TAIL_FAR_AT);
    for (i, mut c) in tail.far.into_iter().enumerate() {
        if !fresh(&c, candidates) {
            continue;
        }
        let freq = word_freq(&c).unwrap_or(0.0);
        let start = after.min(candidates.len());
        // 纠错出来的不算：多出名额的纠错候选挪到了最后面（settle_corrections），排在它们后面就又成了
        // 「纠错排在正常候选前面」（`niha` 的「内涵」）
        let commoner = |x: &Candidate| {
            x.consumed >= total
                && !is_raw_candidate(x)
                && x.features.typo_count == 0.0
                && word_freq(x).unwrap_or(0.0) >= freq
        };
        // 候选快满了（max 个）时别插到会被截掉的地方，词总要在候选里；后面还有几个都要留位置，
        // 实在放不下时截掉的是后面不常用的
        let last = max.saturating_sub(far - i).max(after);
        let at = candidates[start..]
            .iter()
            .rposition(commoner)
            .map_or(start, |j| start + j + 1)
            .min(last);
        c.consumed = total;
        c.score = candidates.get(at.wrapping_sub(1)).map_or(c.score, |p| p.score);
        candidates.insert(at, c);
        after = at + 1;
    }
    make_scores_monotonic(candidates);
    candidates.truncate(max);
}

/// 整条管线的最后一步：纠错是「添加可疑的候选」，有名额，不许成片排在正常候选前面。
///
/// 1. 输入照着字母读得通时（有一个用完整个输入的照着打的读法，见 [`is_typed_reading`]），纠错的候选不排在
///    第一个照着打的读法前面，除非它用的音节更少（`jintiam` 的「今天」）。[`typos_after_typed`] 在拼句首词之前
///    拦过一次；这里是最后一步，后面再没有按位置挪候选的步骤能把它冲掉。
/// 2. 排第一的不是纠错出来的时，纠错的候选只留最前面的 [`TYPO_QUOTA`] 个在原来的位置，其余的挪到整个列表的
///    最后面（不删：纠错只「加」）。以前整句、整词的纠错结果成片接在第一页的句首词后面：`nishi` 第 12 到 36 个
///    全是 n 当成 j、b、m 纠出来的「即使、笔试、迷失……」，ni 剩下的单字、换切法的词都被压到第五页以后。
///    第一名读得通（全拼、补全、简拼都算：`mhw` 的「美猴王」）时，按错键的可能性本来就小，值得一看的只有最好的那几个。
///
/// 排第一的本身就是纠错出来的（`zhognguo`、`nihoa` 本来就读不通，`jintiam` 纠了以后音节更少）时不限名额：
/// 这时纠错的就是正经候选。`total` 是整个输入的字节数。
///
/// 名额先给用户选过的（选得多的在前），别的按原来的先后。以前选过的不占名额也不挪，可是「选过」认的是字，不是这么打的：
/// 用 `jing` 选过的「经、惊、竟、静」，打 `ming` 时把 m 当成按错的 j 也读得出来，全都留在原位。用上几天，常用字词
/// 差不多都选过，名额就形同虚设了（照日常句子学一遍以后，逐键 2.4 万个前缀里有三千多个超过 3 个）。
fn settle_corrections(candidates: &mut Vec<Candidate>, total: usize) {
    let correction = |c: &Candidate| !is_raw_candidate(c) && c.features.typo_count > 0.0;
    if !candidates.iter().any(correction) {
        return;
    }

    // 1. 让位：音节不比照着打的读法少的纠错候选，不排在那个读法前面
    let mut changed = yield_to_typed(
        candidates,
        |c| c.consumed >= total && is_typed_reading(c),
        |c| c.consumed >= total && correction(c),
    );

    // 2. 名额：第一名不是纠错的时，排在正常候选前面的纠错候选最多 TYPO_QUOTA 个
    let top_corrected = candidates
        .iter()
        .find(|c| !is_raw_candidate(c))
        .is_some_and(correction);
    let last_normal = candidates
        .iter()
        .rposition(|c| !is_raw_candidate(c) && !correction(c));
    if let (false, Some(last_normal)) = (top_corrected, last_normal) {
        let mut quota: Vec<usize> = (0..last_normal).filter(|&i| correction(&candidates[i])).collect();
        if quota.len() > TYPO_QUOTA {
            let heat = |i: usize| candidates[i].features.history_use_count;
            // 稳定排序：热度一样（多半都是 0）时保持原来的先后
            quota.sort_by(|&a, &b| heat(b).total_cmp(&heat(a)));
            quota.truncate(TYPO_QUOTA);
            let mut keep = Vec::with_capacity(candidates.len());
            let mut rest = Vec::new();
            for (i, c) in candidates.drain(..).enumerate() {
                if i < last_normal && correction(&c) && !quota.contains(&i) {
                    rest.push(c);
                } else {
                    keep.push(c);
                }
            }
            // 接在最后一个正常候选后面（原来就在最后的纠错候选之前），先后不变
            let at = keep
                .iter()
                .rposition(|c| !is_raw_candidate(c) && !correction(c))
                .map_or(keep.len(), |i| i + 1);
            keep.splice(at..at, rest);
            *candidates = keep;
            changed = true;
        }
    }
    if changed {
        make_scores_monotonic(candidates);
    }
}

/// 照着打、打全了、整个输入正好是词库里一个够常用的词（[`EXACT_PROTECT_MIN_FREQ`]）。
fn is_exact_frequent_word(c: &Candidate) -> bool {
    c.words.len() == 1
        && c.words[0].known
        && c.words[0].freq >= EXACT_PROTECT_MIN_FREQ
        && c.features.coverage_score >= 1.0
        && c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.full_jianpin == 0.0
        && !c.features.fuzzy
}

/// 照着打的读法本身就是词库里一个够常用的词时，模糊音兜底的词排在第一个这样的词后面
/// （`penyou`：喷油、朋友；`zuijing`：最精、最近）。
///
/// 照着打只能几个字硬凑（`shengme` 没有 sheng me 这个词）时不动，模糊音的词照旧排第一（什么）：
/// 那时它多半才是用户要的。用户选过的模糊音词也不动。
fn fuzzy_after_exact_word(candidates: &mut Vec<Candidate>) {
    let Some(first) = candidates.iter().position(is_exact_frequent_word) else {
        return;
    };
    let yields = |c: &Candidate| c.features.fuzzy && c.features.history_use_count == 0.0;
    if !candidates[..first].iter().any(yields) {
        return;
    }
    let mut moved = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < first && yields(&c) {
            moved.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = keep.iter().position(is_exact_frequent_word).map_or(keep.len(), |i| i + 1);
    keep.splice(at..at, moved);
    make_scores_monotonic(&mut keep);
    *candidates = keep;
}

/// 打全了、整个输入正好是一个够常用的词（[`EXACT_PROTECT_MIN_FREQ`]）时，补全出来的候选都排在这些词后面。
///
/// [`protect_exact_input`] 只认第一个这样的词：它已经排第一时什么都不挪。`fangxiangji` 第一个是「放像机」，
/// 补全的「方向键」（jian）就一直压在同样打全了的「芳香剂」前面。补全只能「加」候选，不能抢打全了的词的位置。
/// 用户选过的补全不挪。
///
/// 几个词拼的、字连起来照这个读音就是这样一个词的（[`is_word_composition`]：taita 的「太 | 他」）也算：
/// 以前它和补全出来的「太太」只差最后一个字，被 [`compose_candidates`] 去掉、再当同音词「太他」补回来；
/// 补全不能再这样挤掉打全了的整句以后，它留在原位，得一样当词。
fn completions_after_exact_words(candidates: &mut Vec<Candidate>) {
    let exact_word = |c: &Candidate| {
        is_exact_frequent_word(c)
            || (is_word_composition(c)
                && c.features.coverage_score >= 1.0
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.features.full_jianpin == 0.0
                && !c.features.fuzzy)
    };
    let Some(last) = candidates.iter().rposition(exact_word) else {
        return;
    };
    let yields = |c: &Candidate| c.features.prefix_completion > 0.0 && c.features.history_use_count == 0.0;
    if !candidates[..last].iter().any(yields) {
        return;
    }
    let mut moved = Vec::new();
    let mut keep = Vec::with_capacity(candidates.len());
    for (i, c) in candidates.drain(..).enumerate() {
        if i < last && yields(&c) {
            moved.push(c);
        } else {
            keep.push(c);
        }
    }
    let at = keep.iter().rposition(exact_word).map_or(keep.len(), |i| i + 1);
    keep.splice(at..at, moved);
    make_scores_monotonic(&mut keep);
    *candidates = keep;
}

/// 两个候选的音节一样（整词和拼凑出来的整句：启动器 / 启动 | 其）。
fn same_syllables(a: &Candidate, b: &Candidate) -> bool {
    a.pinyin.split_whitespace().eq(b.pinyin.split_whitespace())
}

/// 不靠纠错、补全、整个输入是一个够常用（[`EXACT_PROTECT_MIN_FREQ`]）的词库词的候选里，最少几个音节。
fn fewest_exact_syllables(candidates: &[Candidate]) -> Option<usize> {
    candidates
        .iter()
        .filter(|c| {
            c.words.len() == 1
                && c.words[0].known
                && c.words[0].freq >= EXACT_PROTECT_MIN_FREQ
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && c.features.coverage_score >= 1.0
        })
        .map(|c| c.pinyin.split_whitespace().count())
        .min()
}

/// 用户在设置里加的自定义词排最前（语言模型不认识它们，光靠词频排不上来）。
///
/// 纠错（#269）和末音节补全（#373）读出来的不提，简拼照常：导入的自定义词里常有词库本来就有的常用词，
/// 打 `nishi` 时，纠错的「及时」不能顶掉「你是」；打 `zhongdi` 时，补全的「重点」不能顶掉「种地」。
///
/// 读音也要是自定义词写的那种：加的是「同行 tong hang」，打 `tongxing` 时「同行」不提到「通行」前面。
impl Engine {
    fn promote_custom(&self, candidates: &mut [Candidate]) {
        let custom = |c: &Candidate| {
            c.words.len() == 1
                && c.features.typo_count == 0.0
                && c.features.prefix_completion == 0.0
                && self.lexicon.is_custom_reading(&c.text, &c.pinyin)
        };
        if candidates.iter().any(custom) {
            // 稳定排序：自定义词之间、其余候选之间都保持原来的顺序
            candidates.sort_by_key(|c| !custom(c));
        }
    }
}

/// 自定义词的转义：`\n` 换行、`\t` 制表符、`\\` 反斜杠，其余原样。
pub fn unescape_custom(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// 只打一个声母（l、b、zh）时固定排第一的字：词库按读音分的词频把它们排得太后
/// （了 le 348 万，来 1484 万；不 299 万，把 380 万），而且第一个候选不该随上文、选过的字变来变去
/// （#156）。没列的声母照词频排。
const SINGLE_INITIAL_TOP: &[(&str, &str)] = &[
    ("b", "不"),
    ("d", "的"),
    ("g", "个"),
    ("h", "和"),
    ("j", "就"),
    ("l", "了"),
    ("n", "你"),
    ("q", "去"),
    ("r", "人"),
    ("s", "是"),
    ("sh", "是"),
    ("t", "他"),
    ("w", "我"),
    ("y", "一"),
    ("z", "在"),
    ("zh", "这"),
];

/// 输入只是一个声母时，把 [`SINGLE_INITIAL_TOP`] 里的字挪到第一个（在选过最多的字前面；
/// 自定义词、自定义编码之后还会排到它前面）。候选里没有这个字就不动。
///
/// 第一个已经是常选的字（[`promote_picked`] 按 [`strongly_picked`] 提上来的，比如这几天一直在打「赖」）
/// 时不动：首选跟着用户最近的习惯变，不再死钉着「了」（#156）。
fn pin_single_initial(input: &str, candidates: &mut Vec<Candidate>) {
    let Some(&(_, top)) = SINGLE_INITIAL_TOP.iter().find(|(key, _)| *key == input) else {
        return;
    };
    if let Some(i) = candidates
        .iter()
        .position(|c| c.text == top && c.words.len() == 1)
    {
        // 只打一个声母时候选都是简拼出来的（is_picked 不认），这里单独看：最近常选的单字排第一
        let strong = candidates
            .iter()
            .enumerate()
            .filter(|(j, c)| {
                *j != i
                    && c.text.chars().count() == 1
                    && c.features.typo_count == 0.0
                    && c.features.history_use_count >= STRONG_PICK_HEAT
                    && c.features.history_use_count >= 2.0 * candidates[i].features.history_use_count.max(0.5)
            })
            .max_by(|a, b| a.1.features.history_use_count.total_cmp(&b.1.features.history_use_count))
            .map(|(j, _)| j);
        if let Some(j) = strong {
            let c = candidates.remove(j);
            candidates.insert(0, c);
            return;
        }
        let pinned = candidates.remove(i);
        candidates.insert(0, pinned);
    }
}

/// 用户上次给这串输入选过的候选往前放（微信输入法的 FirstUserCandidateRanker /
/// SingleUserWordCanbeSecond）。
///
/// - 词和整句：选得最多的那个放第一（第一个候选被选得更多时不动）。
/// - 单字：第一个候选一般不动——偶尔选一次生僻字，不该让它以后一直顶掉这个音节最常用的字；
///   选过的字按热度从第二位起排（#161：找过一次的字下次就在第一页，不只提选得最多的那一个），
///   最多 [`PICKED_CHARS_MAX`] 个，免得几次手滑把常用字挤到第二页。
///   但最近常选的字（[`strongly_picked`]：选了好几次、比第一个选得多得多）排第一，首选跟着习惯变（#156）；
///   热度按 30 天半衰，不再选了就慢慢退回去，又选回原来的字时更快。
///   两样都有时（xian 选过「西安」也选过「先」）词照样放第一，字跟在后面。
///
/// 只看「这个候选本身被选过」（不算末词命中），而且要精确匹配（不是纠错、补全出来的）。
/// 热度（`history_use_count`，衰减过的）不到 [`learn::MIN_PICK_HEAT`] 的不算：
/// 误选一次的词一个月以后就不再一直顶在前面。
fn promote_picked(candidates: &mut Vec<Candidate>) {
    let single = |c: &Candidate| c.text.chars().count() <= 1;
    let heat = |c: &Candidate| c.features.history_use_count;
    let mut changed = false;
    // 词和整句：选得最多的放第一（一样多时取靠前的）
    let best_word = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| !single(c) && is_picked(c))
        .max_by(|a, b| heat(a.1).total_cmp(&heat(b.1)).then_with(|| b.0.cmp(&a.0)))
        .map(|(i, _)| i);
    if let Some(best) = best_word.filter(|&i| i > 0) {
        // 第一个候选被选得更多（比如常选的单字），就不动它
        if heat(&candidates[0]) < heat(&candidates[best]) {
            let c = candidates.remove(best);
            candidates.insert(0, c);
            changed = true;
        }
    }
    // 单字：第一个候选之后，按热度排选过的字，最多 PICKED_CHARS_MAX 个
    let mut picked: Vec<usize> = (1..candidates.len())
        .filter(|&i| single(&candidates[i]) && is_picked(&candidates[i]))
        .collect();
    // 稳定排序：热度一样时保持原来（按词频）的先后
    picked.sort_by(|&a, &b| heat(&candidates[b]).total_cmp(&heat(&candidates[a])));
    picked.truncate(PICKED_CHARS_MAX);
    if !picked.is_empty() {
        let moved: Vec<Candidate> = picked.iter().map(|&i| candidates[i].clone()).collect();
        let mut rest = Vec::with_capacity(candidates.len());
        for (i, c) in std::mem::take(candidates).into_iter().enumerate() {
            if !picked.contains(&i) {
                rest.push(c);
            }
        }
        let first_strong = rest.first().is_some_and(|first| strongly_picked(&moved[0], first));
        let at = if first_strong { 0 } else { rest.len().min(1) };
        rest.splice(at..at, moved);
        *candidates = rest;
        changed = true;
    }
    if changed {
        make_scores_monotonic(candidates);
    }
}

/// [`promote_picked`]：选过的单字最多提前几个。
const PICKED_CHARS_MAX: usize = 3;

/// 一个字选了这么多次（衰减过的热度）以后，才可能顶掉第一个候选（[`strongly_picked`]）。
/// 选个三五次只排第二（#161 找过的字在第一页就行）；连着打一阵子（礼单上全是「赖」）才换首选（#156）。
const STRONG_PICK_HEAT: f32 = 6.0;

/// `picked` 是最近常选的字，该排到 `first` 前面：热度到 [`STRONG_PICK_HEAT`]，而且是 `first` 的两倍以上
/// （`first` 自己也常选时就不换，免得两个字来回跳）。误选一两次不算。
fn strongly_picked(picked: &Candidate, first: &Candidate) -> bool {
    let heat = picked.features.history_use_count;
    is_picked(picked) && heat >= STRONG_PICK_HEAT && heat >= 2.0 * first.features.history_use_count.max(0.5)
}

/// 这个候选本身被精确选过（不是靠末词命中、纠错或补全出来的），而且热度够
/// [`learn::MIN_PICK_HEAT`]（误选一次、过了一个月就不算）。
fn is_picked(c: &Candidate) -> bool {
    f64::from(c.features.history_use_count) >= learn::MIN_PICK_HEAT
        && c.features.typo_count == 0.0
        && c.features.prefix_completion == 0.0
        && c.features.full_jianpin == 0.0
}

/// 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变。
fn make_scores_monotonic(candidates: &mut [Candidate]) {
    for i in 1..candidates.len() {
        if candidates[i].score >= candidates[i - 1].score {
            candidates[i].score = candidates[i - 1].score - 1e-3;
        }
    }
}

/// 句首词只在多音节输入里有意义，而且只能在音节边界上切。
///
/// 单音节的 `dan` 不该出「大」（da + 剩个 n），`xian` 不该出「下」：
/// 那是把一个打完的音节拆开了，只会把第一页塞满没用的字。
/// 第一个整句候选是精确全拼时，句首词必须正好用完它的前几个音节；
/// 是简拼或纠错结果时没法对齐字母，只要求它至少两个音节。
///
/// 返回被筛掉、但换一种切法也说得通的词：词本身是完整全拼，剩下的字母也能整个切成
/// 音节（houxuanci 里的「后续」= hou xu | an ci）。它们不该挤进前几页，长尾里补上
/// （位置见 [`Engine::append_more_candidates`]）。
fn prefix_on_syllable_boundaries(
    result: &[Candidate],
    normalized: &str,
    prefix: &mut Vec<Candidate>,
) -> Vec<Candidate> {
    let Some(top) = result.iter().find(|c| !is_raw_candidate(c)) else {
        prefix.clear();
        return Vec::new();
    };
    // 儿化的音节（wanr）按「音节 + r」两段算：第一名是「玩儿」时，wan 的单字（玩、万）照样是句首词
    let syllables_of = |c: &Candidate| -> Vec<String> {
        c.pinyin
            .split_whitespace()
            .flat_map(|s| match s.strip_suffix('r') {
                Some(base) if !base.is_empty() && s != "er" => {
                    vec![base.to_string(), "r".to_string()]
                }
                _ => vec![s.to_string()],
            })
            .collect()
    };
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let syllables = syllables_of(top);
    // 最后一个音节前面的都和字母对得上：只是末音节补全出来的（daziy 的「打字员」da zi yuan），不是简拼
    let head_aligned = syllables
        .split_last()
        .is_some_and(|(_, head)| letters.starts_with(&head.concat()));
    if syllables.len() >= 2
        && (top.features.full_jianpin > 0.0
            || (syllables.concat().len() > letters.len() + 2 && !head_aligned))
    {
        // 简拼（zgrm）字母和音节对不上，不按边界筛。
        // 以前只看长度：末音节补全出三个以上字母时（y -> yuan、zh -> zhuang）也被当成简拼整个不筛，
        // 纠错出来的句首字（daziy 的「带、代、待」dai）排到 da 的常用字前面，「大」「打」反而被挤掉
        return Vec::new();
    }
    // 第一名是纠错出来的（yusezhi 的「越职」yue zhi、gaj 的「感」gan）时，用户照着打的读法
    // （雨色质 yu se zhi、噶举 ga j…）的音节边界也算：纠错的音节对不上字母，只按它对齐的话
    // 句首词和第一个音节的单字全被筛掉，候选只剩几个纠错出来的整词
    // 第一名是模糊音兜底的词（kaoyang 的「考研」按 kao yang 显示，实际是 kao yan）时也一样：
    // 按它对齐会把照着打的「烤烟…」（kao yan | g）筛掉
    let typed = (top.features.typo_count > 0.0 || top.features.fuzzy)
        .then(|| {
            result.iter().find(|c| {
                !is_raw_candidate(c)
                    && c.features.typo_count == 0.0
                    && c.features.full_jianpin == 0.0
                    && !c.features.fuzzy
                    && c.words.iter().all(|w| w.known)
            })
        })
        .flatten()
        .map(syllables_of)
        // 最后一个音节可以是补全出来的（saj 的「撒娇」sa jiao），比字母长；对齐只看它前面的音节
        .filter(|s| s.len() >= 2);
    let corrected_top = top.features.typo_count > 0.0 || top.features.fuzzy;
    if syllables.len() < 2 && typed.is_none() && !corrected_top {
        prefix.clear();
        return Vec::new();
    }
    // 从头对齐：补全和纠错只改动对不上的那一段，前面对得上的音节边界照样可信
    let mut boundaries = Vec::new();
    for syllables in std::iter::once(&syllables).chain(typed.as_ref()) {
        let mut at = 0;
        for syllable in syllables.iter().take(syllables.len().saturating_sub(1)) {
            if !letters[at..].starts_with(syllable.as_str()) {
                break;
            }
            at += syllable.len();
            if !boundaries.contains(&at) {
                boundaries.push(at);
            }
        }
    }
    let exact = top.features.typo_count == 0.0;
    let mut other_splits = Vec::new();
    // consumed 此时是字母数（音节图里的位置，不含隔音符）
    prefix.retain(|p| {
        let used = p.consumed;
        if exact && p.features.typo_count > 0.0 {
            return false;
        }
        if boundaries.contains(&used) {
            return true;
        }
        // 只打了首字母的 a、o、e 记成大写
        let typed_letters = p
            .pinyin
            .split_whitespace()
            .collect::<String>()
            .eq_ignore_ascii_case(&letters[..used]);
        // 第一名是纠错出来的：照着打的字母读出来的句首词一个都不筛（纠错只能「加」候选）。
        // jitnian 的第一名「今天」（jin tian）和字母一个边界都对不上，没有这条时整个候选框只剩「今天」「金田」，
        // ji 的单字全没了；gajg 的「尬」「嘎」、om 的「哦」也是
        if !exact && p.features.typo_count == 0.0 && typed_letters {
            return true;
        }
        if exact && used < letters.len() && typed_letters && splits_into_syllables(&letters[used..]) {
            other_splits.push(p.clone());
        }
        false
    });
    // 整句候选本身的开头（你好中国 -> 你好）最可能是对的，越长越省事，排最前
    let head = |p: &Candidate| top.text.starts_with(&p.text);
    prefix.sort_by_key(|p| std::cmp::Reverse(if head(p) { p.text.chars().count() } else { 0 }));
    // 长的在前（同样长的保持束搜索给的顺序）
    other_splits.sort_by_key(|p| std::cmp::Reverse(p.text.chars().count()));
    other_splits
}

/// 这串字母能不能整个切成合法的全拼音节（an ci、ci）。
///
/// 没有元音的音节（ng、hm、hng，「嗯」「噷」「哼」）不算：linglianjie 切成 li | ng lian jie
/// 没人会这么打，算进去的话 li 的几百个单字都成了「换一种切法」的候选。
fn splits_into_syllables(letters: &str) -> bool {
    let mut ok = vec![false; letters.len() + 1];
    ok[0] = true;
    for end in 1..=letters.len() {
        for len in 1..=6.min(end) {
            let syllable = &letters[end - len..end];
            if ok[end - len] && crate::syllable::has_vowel(syllable) && is_valid(syllable) {
                ok[end] = true;
                break;
            }
        }
    }
    ok[letters.len()]
}

/// 双拼读得通时，简拼的词插在双拼候选的第几个后面（见 [`Engine::add_shuangpin_abbrev_words`]）。
///
/// 和下面两个数一起按评测定的（全拼的评测集翻成小鹤、自然码的双拼键，8342 条；jianpin.tsv 翻成双拼简拼）：
/// 插在第 5 个后面、最多 6 个、词频 1000 以上时，双拼打全了的 top1 / top3 / top9 和关掉时一条不差，
/// 简拼的 top9 从 0 到 88%；插在第 1 个后面 top3 少 136 条，插在第 3 个后面、不限个数 top9 少 10 条。
const SHUANGPIN_ABBREV_AFTER: usize = 5;

/// 双拼读得通时最多加几个简拼的词。
const SHUANGPIN_ABBREV_WORDS: usize = 6;

/// 双拼读得通时，最多几个键还试简拼：再长就是打全了的两个音节以上（nihk），简拼的词只是添乱，还要多搜一遍。
/// 读不通时（sm、wmdj）不限。
const SHUANGPIN_ABBREV_MAX_KEYS: usize = 4;

/// 双拼候选用掉的全拼字节数换回双拼键的字节数（一个音节都不到的去掉）。
fn map_shuangpin_consumed(
    result: &mut Vec<Candidate>,
    decoded: &crate::shuangpin::Decoded,
    raw: &str,
    display_len: usize,
    leading: usize,
) {
    result.retain_mut(|c| {
        let used = if is_raw_candidate(c) {
            display_len
        } else {
            decoded.raw_bytes(c.consumed, display_len)
        };
        c.consumed = if used >= display_len {
            raw.len()
        } else {
            leading + used
        };
        used > 0
    });
}

/// 全拼对不上时用的简拼图，走不通的不给。
///
/// - 全是声母（zg、jzm）：只有一张，每个音节都只打了声母；
/// - 有 a、o、e，没有别的元音（aq、zyaq、jjfa）：可能也全是首字母（安全、注意安全、解决方案），比下面多一张；
/// - 有韵母（kyi、yongzwen）：全拼混简拼，每个音节可以打全也可以只打声母。
///   jjfa 也可能是 j j fa（经济法），两张都搜，按分数比。
///
/// 全拼加补全已经能解释时（`explained`，[`SyllableGraph::explained_by_pinyin`]，打到一半的 yanzhon）只看第一种：
/// 结果一样，混简拼的路径却多得多，长句逐键会从几毫秒涨到几十毫秒。
fn abbrev_graphs(parsed: &crate::syllable::ParsedInput, explained: bool) -> Vec<SyllableGraph> {
    use crate::syllable::{is_jianpin_letter, jianpin_vowel};
    let consonants = all_consonants(parsed);
    if explained && !consonants {
        return Vec::new();
    }
    let initials = parsed
        .letters
        .iter()
        .all(|&b| is_jianpin_letter(b) || jianpin_vowel(b).is_some());
    let modes = [
        initials.then_some(GraphMode::Jianpin),
        (!consonants).then_some(GraphMode::Mixed),
    ];
    modes
        .into_iter()
        .flatten()
        .map(|mode| {
            let options = GraphOptions {
                mode,
                allow_erhua: false,
                typo: false,
                completion: false,
            };
            SyllableGraph::build(parsed, options)
        })
        .filter(SyllableGraph::has_complete_path)
        .collect()
}

/// 整串都是声母，没有元音（zg、jzm）。
fn all_consonants(parsed: &crate::syllable::ParsedInput) -> bool {
    parsed
        .letters
        .iter()
        .all(|&b| crate::syllable::is_jianpin_letter(b))
}

/// 简拼也试了的输入（见 [`Engine::run_query`]）里，照着打全了的也说得通的有两种，不能让简拼出来的一长串词压没了：
///
/// - 同一个元音连着打（aa、ooo）：就是「啊啊」「哦哦哦」，排第一，「嗷嗷」「暗暗」在后面；
/// - 正好是一个没有元音的音节（ng）：是「嗯」也是「那个」「能够」，谁更常用谁在前，「嗯」至少排第二。
///   不常用的字（hm 的「噷」）不提，照分数排。
fn keep_typed_out(parsed: &crate::syllable::ParsedInput, candidates: &mut Vec<Candidate>) {
    let letters = &parsed.letters;
    let repeated = letters.len() > 1 && letters.windows(2).all(|w| w[0] == w[1]);
    let typed_out = |c: &Candidate| {
        let whole = is_typed_reading(c) && c.features.prefix_completion == 0.0 && c.features.coverage_score >= 1.0;
        whole && (repeated || (is_exact_frequent_word(c) && !c.pinyin.contains(' ')))
    };
    let place = usize::from(!repeated);
    let Some(at) = candidates.iter().position(typed_out).filter(|&at| at > place) else {
        return;
    };
    let mut c = candidates.remove(at);
    // 分数夹在前后两个之间，后面再按分数排先后也不变
    c.score = match place {
        0 => candidates[0].score + 1e-3,
        _ => (candidates[0].score + candidates[1].score) / 2.0,
    };
    candidates.insert(place, c);
}

/// 翻页长尾（[`Engine::append_more_candidates`] 补在前几页后面的）分几层，按这里的先后排。
///
/// 整套候选的层次（从前往后）：束搜索的整句 / 整词（[`protect_exact_input`]、[`compose_candidates`] 定先后，
/// 用户选过的提前），整个输入对得上的词库同音词（插在束搜索的整词后面），句首候选，然后是这里的长尾。
/// 输入框里显示的切法是用户看着打的那一种：整句不对时接下来多半是按它一个字一个字选，所以它的常用字排在
/// 换一种切法才对得上的词（ling li | an jie 的「凌厉」）前面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TailTier {
    /// 用完整个输入、束搜索没留下的（纠错、补全出来的整词等）
    Whole,
    /// 按显示的切法、从开头起的多字词
    HeadWord,
    /// 按显示的切法、第一个音节的常用字
    HeadChar,
    /// 换一种切法才对得上的多字词（houxuanci 的「后续」= hou xu | an ci）
    OtherSplitWord,
    /// 第一个音节的生僻字（频次小于 1，见 [`crate::lexicon::LexEntry::is_rare`]）
    RareChar,
    /// 换一种切法才对得上的单字
    OtherSplitChar,
}

/// 长尾里的生僻字：频次不到 1（[`crate::lexicon::LexEntry::is_rare`]）的单字。
fn is_rare_char(c: &Candidate) -> bool {
    matches!(
        c.words.as_slice(),
        [w] if w.text.chars().count() == 1 && crate::lexicon::is_rare_freq(w.freq)
    )
}

/// 全拼和只打声母的音节混着的候选（k yi -> 可以，yong z wen -> 用中文）。
fn is_mixed_jianpin(c: &Candidate) -> bool {
    c.features.full_jianpin > 0.0
        && c.pinyin
            .split_whitespace()
            .any(|s| !crate::syllable::is_abbrev_syllable(s))
}

/// 有只打了首字母的 a、o、e 开头的音节（安全 aq、偶尔 oe）：候选拼音里写成大写。
fn has_vowel_initial(c: &Candidate) -> bool {
    c.pinyin.split_whitespace().any(|s| matches!(s, "A" | "O" | "E"))
}

/// 硬凑的简拼：全拼和声母混着的（he l l o -> 合理了哦），或者好几个词、里面有只打了首字母的 a、o、e 的
/// （h e l l o -> 好恶劣了哦）。英文词、名字多半都能这样凑出来，说明不了打的是拼音。
fn is_squeezed_jianpin(c: &Candidate) -> bool {
    is_mixed_jianpin(c) || (is_sentence(c) && has_vowel_initial(c))
}

/// 最后一个音节之前就有只打了声母的音节。
fn abbrev_before_last(c: &Candidate) -> bool {
    let syllables: Vec<&str> = c.pinyin.split_whitespace().collect();
    syllables.len() >= 2
        && syllables[..syllables.len() - 1]
            .iter()
            .any(|s| crate::syllable::is_abbrev_syllable(s))
}

/// [`english_position`]：前几个留给中文。
const BEHIND_CHINESE: usize = 5;

/// [`english_position`]、[`drop_forced_chinese`]：有简拼的词算不算常用。雾凇、万象的频次一个尺度，到这个数的两字词各有两万来个。
const COMMON_ABBREV_FREQ: f64 = 20_000.0;

/// 照打全的一个词：用完整个输入，没纠错，不是模糊音兜底猜的，每个音节都打全了（she -> 社、change -> 嫦娥）。
/// 不看词频，够常用的见 [`is_exact_frequent_word`]。
fn is_typed_word(c: &Candidate) -> bool {
    let f = &c.features;
    c.words.len() == 1
        && c.words[0].known
        && f.coverage_score >= 1.0
        && f.typo_count == 0.0
        && f.prefix_completion == 0.0
        && f.full_jianpin == 0.0
        && !f.fuzzy
}

/// 认识的英文词小写打出来（reporter）放在第几位，看中文是怎么来的：
///
/// - 词库里有照这个拼音打全的词（[`is_typed_word`]：she、long、change -> 嫦娥），词冷僻（danger -> 单个儿）也一样；
///   或者排第一的是只打声母的简拼（by -> 不要、pdf -> 破大防）：前 5 个留给中文；
/// - 排第一的也是简拼，可是里面有 a、o、e 开头的字（ask -> 奥斯卡、ok -> 偶看）：英文词十个有九个带元音，多半就是英文，
///   排第一。只有两个字母、又凑得出常用词的（as -> 按时、or -> 偶然，[`COMMON_ABBREV_FREQ`]）排第二；
/// - 排第一的是一个词，最后一个音节没打完（bug -> 不过）：多半还在打拼音，英文排第二。
///   双拼里音节都打全的短语也是（小鹤的 bungle -> 不能了）；
/// - 排第一的是几个词硬凑的（reporter -> 热破如图二、mysql -> 没有失去了）、中间就有只打了声母的音节
///   （hello -> he l l o）、靠纠错或模糊音猜的（chance -> 敞车）、没有认识的词的：英文排第一。
///
/// 以前只看整串字母能不能切成拼音，能切就把前 5 个全留给中文，凑出来的是什么不管：全拼下雾凇词库里
/// 一千四百多个英文词排在第 6，前面全是「热破如图二」这种。
fn english_position(candidates: &[Candidate], shuangpin: bool) -> usize {
    let Some(first) = candidates.first() else {
        return 0;
    };
    let f = &first.features;
    let jianpin = f.full_jianpin > 0.0 && !is_mixed_jianpin(first);
    if candidates.iter().any(is_typed_word) {
        BEHIND_CHINESE
    } else if f.typo_count > 0.0
        || f.fuzzy
        || !first.words.iter().any(|w| w.known)
        || (is_mixed_jianpin(first) && abbrev_before_last(first))
    {
        0
    } else if is_sentence(first) {
        let typed_out = f.full_jianpin == 0.0 && f.prefix_completion == 0.0;
        usize::from(shuangpin && typed_out)
    } else if jianpin && has_vowel_initial(first) {
        let common = first.words[0].freq >= COMMON_ABBREV_FREQ;
        usize::from(common && first.pinyin.split_whitespace().count() == 2)
    } else if jianpin {
        BEHIND_CHINESE
    } else {
        1
    }
}

/// 大小写是特意打成这样的，要的就是原样上屏：字母全是大写（AI、PDF、T 恤的 T），或者小写后面又有大写、
/// 而且是词表里的英文词（MySQL、OpenAI）。拼音没人这么打：开着大写锁定时字母直接交给应用，到不了这里，
/// 只能是一直按着 Shift 打的。以前不看这个，能读成拼音就当拼音：PDF 第一个是「破大防」，AI 是「爱」，
/// HR、PM 连原样的候选都没有。
///
/// 只有开头大写的不算（Nihao、Wang）：打完「（」Shift 松得慢一点，接着的拼音就带上了大写。
/// 不是英文词的混写（woyongAI）也不算，多半是一句话里夹着缩写。
fn deliberate_case(display: &str, known_english: bool) -> bool {
    let letters = || display.bytes().filter(u8::is_ascii_alphabetic);
    if letters().all(|b| b.is_ascii_uppercase()) {
        return letters().next().is_some();
    }
    known_english && letters().skip_while(u8::is_ascii_uppercase).any(|b| b.is_ascii_uppercase())
}

/// 原始串 / 英文候选（append_raw_candidate 插进来的）。
fn is_raw_candidate(c: &Candidate) -> bool {
    c.words.len() == 1 && c.words[0].pinyin.is_empty() && c.features.coverage_score == 0.0
}

/// 整个输入是不是只有一个音节、两个音节……（按第一个非原始串候选的拼音数）。
/// 整句的名额按几个音节算（[`sentence_cap`]）：看照着打的读法里排第一的（不纠错、不是模糊音兜底的），一个都没有才看排第一的。
/// 排第一的可以是纠错出来的、音节更少的词（tebieel 的「特别辣」te bie la），按它算名额就少一个，照着打的
/// 「特别饿了」被挤掉，开关纠错第一页就对不上了（纠错只能「加」候选）
fn syllable_count(result: &[Candidate]) -> usize {
    let mut whole = result.iter().filter(|c| !is_raw_candidate(c));
    whole
        .clone()
        .find(|c| c.features.typo_count == 0.0 && !c.features.fuzzy)
        .or_else(|| whole.next())
        .map(|c| c.pinyin.split_whitespace().count())
        .unwrap_or(0)
}

/// 整句候选：几个词拼起来的、用完整个输入的候选。
fn is_sentence(c: &Candidate) -> bool {
    c.words.len() >= 2 && !is_raw_candidate(c)
}

/// 几个词拼的 `c` 让不让给整词 `word`（[`protect_exact_input`]、翻页长尾补同音词）：[`is_word_composition`]、
/// 比 `word` 常用的不让（nanrd 的「男人 | 的」词频 34936，「男人都」4886；fase 的「发 | 色」5652，「发涩」2125）。
fn yields_to_word(c: &Candidate, word: &Candidate) -> bool {
    is_sentence(c) && !(is_word_composition(c) && word_freq(c) >= word_freq(word))
}

/// 分最高的切法是几个词拼的，可字连起来就是词库里的一个词，而且够常用（[`EXACT_PROTECT_MIN_FREQ`]）：
/// nanrd 的「男人 | 的」、fase 的「发 | 色」、shenmede 的「什么 | 的」。它不是硬凑的整句，按位置挪候选的步骤要把它当词。
///
/// 以前只管只打了首字母的，以为打全了的被当成整句去掉以后，翻页长尾会把它当同音词补回来。可补回来只能排在
/// 束搜索留下的整词、整句后面：fase 的「发色」让给更少见的「发涩」，又因为和它只差最后一个字被去掉，补回来排在
/// 「发涩」「法色」后面；shenmede 留着的「什么 | 的」，还被同音词「什么德」（词频 100）按「三个音节的词排在读音一样的
/// 拼凑整句前面」插到了前头。
fn is_word_composition(c: &Candidate) -> bool {
    word_freq(c).is_some_and(|f| f >= EXACT_PROTECT_MIN_FREQ)
}

/// 只打了首字母的 [`is_word_composition`]：[`compose_candidates`] 不把它当整句去掉。
///
/// 打全了的照旧当整句（只差最后一个字的不留）：去掉以后翻页长尾会把它当同音词补回来，三个音节以上的还插到读音一样的
/// 拼凑整句前面（shejifa 的「设计法」插到「设计 | 发」前面，留在原位反而排在它后面）；只打了首字母的补回来只能排在最后。
fn is_abbreviated_word(c: &Candidate) -> bool {
    c.features.full_jianpin > 0.0 && is_word_composition(c)
}

/// 两个候选只差最后一个字（横向候选词 / 横向候选此）。
///
/// 这种候选一般没必要单独占位置：用户选整句的开头（横向候选），再选最后一个字就行。
/// 四个音节以上、分数和第一条整句接近的（[`CLOSE_SENTENCE_MARGIN`]）、换成了句末语气词的
/// （[`SENTENCE_FINAL_PARTICLES`]）或者最后一个音节是补全出来的留一条。
fn differs_only_at_tail(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    a.len() == b.len() && a.len() >= 2 && a[..a.len() - 1] == b[..b.len() - 1]
}

/// [`compose_candidates`]：分数和第一条整句只差这么多以内的整句算「分数接近」（四个音节以上，
/// [`CLOSE_SENTENCE_MIN_SYLLABLES`]）。分数接近的多留：
///
/// - 开头不一样的不受 [`sentence_cap`] 限制，最多留 [`CLOSE_SENTENCE_CAP`] 条；差得多的多半是硬凑的，照旧只算 3 条，
///   第一页不会满是长句。开发集（A、B、daily 里四个音节以上的输入）不带模型时，排第 4～6 的整句里正好是要的那句
///   只有 12 条，不是的 1071 条；分差 3 以内的留下要的 9 条、不是的 118 条（差 4 以内：10 条、239 条）。
/// - 只差最后一个字的留一条，不占整句名额（爬山把 / 爬山吧，差 0.4 分）。差得多说明最后一个字没什么好犹豫的
///   （带伞 / 带三差 6.8 分、今天好开心 / 开新差 8.9 分），留着是凑数；换成句末语气词的（[`SENTENCE_FINAL_PARTICLES`]）
///   和最后一个音节是补全出来的（jingjiteq 的「经济特区 / 经济特权」）例外，最后一个字本来就拿不准。
///   开发集上留下来的这种整句，四种配置里正好是要的一共 18 条，不是的 385 条；差 3 分以内或者换成语气词的，
///   要的 18 条都在，不是的剩 110 条（带模型时 199 条剩 19 条）。
///
/// 带模型时整句之间分差大得多，开头不一样的几乎不会多留，第一页不会变挤。
const CLOSE_SENTENCE_MARGIN: f64 = 3.0;

/// [`compose_candidates`]：四个音节以上的输入，留下的整句音节切法都一样时，切法不一样的整句里分数最高的那条，
/// 和第一条整句差这么多以内也留，不占整句名额。`qiebuhuifei` 的整句名额全给了「切不会飞、且不会费、且不会飞」，
/// 只差头一个字；「企鹅不会飞」（qi e）排第六，以前第一页没有，要它只能打 qi'e。两种切法差的是几个字是不是一个词，
/// 词级模型分不太清（「且」比「企鹅」常用得多），可用户换一种切法只能重打，比换一个同音字难得多。
/// 三个音节以内不留：两三个字的「整句」多半是几个单字硬凑的，换一种切法更是（`yuewen` 的「与俄文」、
/// `bakuan` 的「把酷安」，留了反倒把要的「阅文」「八款」挤到第四）。见 docs/ENGINE.md「另一种切法」。
const ALT_SEGMENTATION_MARGIN: f64 = 8.0;
const CLOSE_SENTENCE_CAP: usize = 6;
/// 几个音节以上才算分数接近：和 [`sentence_cap`] 放到 3 条的门槛一样，两三个音节的「整句」多半是几个单字硬凑的，
/// 换最后一个字的也是。
const CLOSE_SENTENCE_MIN_SYLLABLES: usize = 4;

/// 句末语气词。长句最后一个字是它们时最没把握：ma、ba、ne、a 读音一样的字多，词级模型又没有「句末」，
/// 分数差得多也不说明什么（万象 nichifanlema 的「吃饭了吗」比「吃饭了嘛」低 5.2 分，jinwanzaodianshuiba 的「睡吧」低 3.1 分）。
/// 只差最后一个字、换成了这些字的整句，分数差得多也留（[`compose_candidates`]）。
const SENTENCE_FINAL_PARTICLES: &str = "吗嘛吧呢啊呀哦喔哈啦了么呗咯嘞噢哇";

/// 最后一个字是不是句末语气词（[`SENTENCE_FINAL_PARTICLES`]）。
fn ends_with_final_particle(text: &str) -> bool {
    text.chars().last().is_some_and(|c| SENTENCE_FINAL_PARTICLES.contains(c))
}

/// 整句候选最多留几个：越长的输入越可能要换个整句，短输入的「整句」多半是两个单字的拼凑。
fn sentence_cap(syllables: usize) -> usize {
    match syllables {
        0..=2 => 1,
        3 => 2,
        _ => 3,
    }
}

/// 第一个整句候选去掉最后一个词（横向候选词 -> 横向候选），作为句首候选。
///
/// 整句只是最后一个词错了时，选它再选最后一个词，比翻页找整句快。
/// 只给精确全拼的整句，开头至少两个音节（一个音节的开头本来就在句首词里）。
/// consumed 先存「用掉的字母数」（不含隔音符），由调用方换算成字节。
fn sentence_head(result: &[Candidate], normalized: &str) -> Option<Candidate> {
    let top = result.iter().find(|c| !is_raw_candidate(c))?;
    if !is_sentence(top)
        || top.features.typo_count > 0.0
        || top.features.prefix_completion > 0.0
        || top.features.full_jianpin > 0.0
    {
        return None;
    }
    let head_words = &top.words[..top.words.len() - 1];
    let syllables: Vec<&str> = head_words
        .iter()
        .flat_map(|w| w.pinyin.split_whitespace())
        .collect();
    if syllables.len() < 2 || head_words.iter().any(|w| !w.known) {
        return None;
    }
    // 拼音要和输入从头对得上，才能知道切在第几个字母
    let letters: String = normalized
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .collect();
    let joined = syllables.concat();
    if !letters.starts_with(&joined) {
        return None;
    }
    // 用分词（词库里的写法）拼出前半截，不按字数切整句：繁体词组转换可能改变字数
    // （计算机 -> 電腦）。开着繁体时由调用方再转一次
    Some(Candidate {
        text: head_words.iter().map(|w| w.text.as_str()).collect(),
        pinyin: syllables.join(" "),
        score: top.score,
        features: Feature::default(),
        words: head_words.to_vec(),
        // 字母数，不含隔音符：调用方用 letters_to_bytes 换算，那边只数字母。
        // 以前这里存的是带隔音符的字符数，换算时每个隔音符多吃掉后面一个字母
        // （xi'an'shi'ji'chang 选「西安市」后只剩 chang；双拼解码后音节间都有隔音符，长句都会中）
        consumed: joined.len(),
    })
}

/// 把整句候选和句首候选排成最终列表，总数不超过 max（原始串/英文候选不会被截掉，位置不变）。
///
/// 照着微信输入法的做法：整句只留几个，而且只差最后一个字的整句不留；
/// 然后是整个输入正好是一个词的候选（同音词），再是句首候选——长的在前、单字在后。
/// 长输入（4 个音节以上）的第一个整句常常不全对，最好的句首候选放第二位。
fn compose_candidates(result: &mut Vec<Candidate>, prefix: Vec<Candidate>, max: usize) {
    let syllables = syllable_count(result);
    let cap = sentence_cap(syllables);
    // 原始串记下原来的位置，排完再插回去
    let raw: Vec<(usize, Candidate)> = result
        .iter()
        .enumerate()
        .filter(|(_, c)| is_raw_candidate(c))
        .map(|(i, c)| (i, c.clone()))
        .collect();
    let whole: Vec<Candidate> = std::mem::take(result)
        .into_iter()
        .filter(|c| !is_raw_candidate(c))
        .collect();

    let mut kept: Vec<Candidate> = Vec::new();
    // 名额满了还留着的那条打全了的整句（见下面的 over_cap），放在句首词后面
    let mut spare: Option<Candidate> = None;
    // 留下了几条「只差最后一个字」的整句（见下面的 tail_of_kept）
    let mut tails = 0usize;
    let mut sentences = 0usize;
    let mut typed_sentences = 0usize;
    // 留下了另一种音节切法的整句没有（见下面的 alt_segmentation）
    let mut alt_segmentation_kept = false;
    // 四个音节以上的输入里，因为「只差最后一个字」被挡掉的、打全了的整句，分数最高的那条（见循环后面）
    let mut blocked_tail: Option<Candidate> = None;
    // 第一名是打全了的、词库里的整词（你好；纠错出来的也算：zhognguo -> 中国）时，比它差
    // JUNK_SENTENCE_MARGIN 以上的整句（泥 | 好、点 | 脑、钟 | 国）是硬凑的，不占位置；用户选过的照留。
    // 模糊音兜底加进来的词（模糊音关着时，ninke 接着上文出「宁可」）不算：照着打的读音（您 | 可）
    // 只能排在它后面，不能被它当成硬凑的整个筛掉
    // 纠错出来的词只在没有照着打的读法时才当基准（zhognguo 本来就读不通）：meiyuo 的「没有」（yuo 当成 you）
    // 当基准的话，照着打的「没雨哦」这些整句全被当成硬凑的去掉，纠错就成了「替换」
    let typed_exists = whole.iter().any(|c| c.features.typo_count == 0.0 && !c.features.fuzzy);
    let top_word = whole
        .first()
        .filter(|c| {
            c.words.len() == 1
                && c.words[0].known
                && c.features.prefix_completion == 0.0
                && !c.features.fuzzy
                && (c.features.typo_count == 0.0 || !typed_exists)
        })
        .map(|c| c.score);
    // 照着打的候选（不纠错、不是模糊音兜底的）
    let typed = |c: &Candidate| c.features.typo_count == 0.0 && !c.features.fuzzy;
    // 其中打全了的：不是末音节补全出来的
    let exact = |c: &Candidate| typed(c) && c.features.prefix_completion == 0.0;
    for c in whole {
        // 词库里有这个词的不算整句，哪怕分最高的切法是几个词拼的：nanrd 排第一的是「男人都」，
        // 「男人 | 的」和它只差最后一个字，以前就这么去掉了，最常用的「男人的」反而一个都没有
        if is_sentence(&c) && !is_abbreviated_word(&c) {
            let junk = top_word.is_some_and(|top| top - c.score > JUNK_SENTENCE_MARGIN);
            if junk && c.features.history_use_count == 0.0 {
                continue;
            }
            let first = kept.is_empty();
            // 照着打的整句只和照着打的比名额，纠错、模糊音兜底出来的整句不占它们的位置（纠错只能「加」候选）：
            // 接着上文打 weihuj，前面全是「委会」「维护」这些纠错的，照着打的「委户籍」「维护及」以前一个都不剩；
            // 后来改成「一个照着打的都没有时留一条」，zhichied 的纠错整句占满名额以后，这一条又被 a、o、e 简拼读出来的
            // 「支持耳朵」占了，纠错关着时排第三的「支持额度」整个没了。
            // 反过来也一样：纠错出来的整句让到照着打的后面以后（chaikaibaozhua 的「拆开爆炸」让给「拆开抱住啊」），
            // 名额可能已经被照着打的整句占满；最好的那一条纠错整句照样留着（放在句首词后面），纠错才是「加」了候选
            let corrected = |c: &Candidate| c.features.typo_count > 0.0;
            // 末音节补全出来的整句和打全了的一起比名额，但不能把打全了的全挤掉（补全也只能「加」候选）：
            // ceha 两个音节只有一个名额，补成 cehao 的「测好」排在前面，照着打的「测哈」以前整个没了；
            // jiera 的「既而啊」、anqua 的「按去啊」也是。打全了的整句最好的那条照样留着，和纠错的一样放在句首词后面：
            // 名额满了说明前面有分更高的，它多半是硬凑的（gesa 的「个 | 撒」、renliziyua 的「人力滋育啊」），不占第一页的好位置
            let spare_exact = exact(&c)
                && spare.is_none()
                && !kept.iter().any(|k| is_sentence(k) && exact(k));
            // 长输入里分数和第一条整句差不多的，也是正经候选，多给名额（CLOSE_SENTENCE_CAP）：
            // chepiaoshangxiedeshidibachexiang 的「第八车厢」只比「底把车厢」低 0.12，以前排第四、被名额挡掉，第一页没有。
            // 只差最后一个字的也只留分数接近的（见下面的 tail_blocked）
            let long_input = syllables >= CLOSE_SENTENCE_MIN_SYLLABLES;
            let close = long_input
                && kept
                    .iter()
                    .find(|k| is_sentence(k))
                    .is_some_and(|best| best.score - c.score <= CLOSE_SENTENCE_MARGIN);
            let cap = if close { cap.max(CLOSE_SENTENCE_CAP) } else { cap };
            let over_cap = if typed(&c) {
                typed_sentences >= cap
            } else {
                sentences >= cap && !(corrected(&c) && !kept.iter().any(corrected))
            };
            // 只差最后一个字的不留，可模糊音兜底、纠错加进来的不能这样挤掉照着打的整句（只能「加」候选）：纠错关着时
            // wencang 第一个是模糊音兜底的「文昌」，照着打的「文 | 藏」以前因为和它只差最后一个字被去掉，开着时「文藏」排第一。
            // 第一名一变，句首词能切的位置也跟着变，开关纠错第一页的词就对不上了（学过以后的「文灿」）。
            // 末音节补全出来的也一样，不能挤掉打全了的：xiangqingjia 的 jia 补成 jiao 的「想请教」以前把照着打的
            // 「想 | 请假」去掉了，前三个是「详情见」「想请教」「像请假」（不变量 completion-only-adds）
            let trust = |c: &Candidate| u8::from(typed(c)) + u8::from(exact(c));
            let tail_of_kept = kept
                .iter()
                .any(|k| trust(k) >= trust(&c) && differs_only_at_tail(&k.text, &c.text));
            // 四个音节以上、分数接近的留一条：整句最后一个字最没把握（多半是句末的语气词），换掉它的那条常常就是要的
            // （zhoumoyiqiqupashanba 的「爬山把 / 爬山吧」、nichifanlema 的「吃饭了嘛 / 吃饭了吗」、
            // zhoumoyaobuyaoyiqiqukanzhan 的「看战 / 看展」）。以前它被去掉，名额给了开头就不一样的「咒魔要不要……」。
            // 留下的这条不占整句名额（见下面）：它只换了最后一个字，占了名额的话，开头就不一样的整句又少一条
            // （womenyongkaiyuanmoxingzuoweitiao 留了「作为条 / 作为调」，第三条「做微调」整个没了）
            // 分数差得多的不留：最后一个字没什么好犹豫的（xiayulejidedaisan 的「带三」比「带伞」低 6.8 分），留着只是凑数。
            // 两种例外，最后一个字本来就拿不准：换成句末语气词的（吗、吧、呢这些读音一样的字多，词级模型又没有「句末」，
            // 分数差得多也不说明什么）；最后一个音节是补全出来的（jingjiteq 的 q 是 qu 还是 quan 本来就没定，
            // 「经济特区」比「经济特权」低得多也得在）
            let uncertain_tail = close
                || (long_input
                    && (ends_with_final_particle(&c.text) || c.features.prefix_completion > 0.0));
            let tail_blocked = tail_of_kept && (!uncertain_tail || tails > 0);
            // 四个音节以上、留下的整句音节切法都一样时，打全了的整句里切法不一样、分数差得不多的那条也留，不占名额
            // （ALT_SEGMENTATION_MARGIN：qiebuhuifei 的「企鹅不会飞」，名额全给了「切不会飞、且不会费……」）
            // 切法只和留下的打全了的整句比：纠错、补全出来的整句拼音本来就不一样，可它们不是这串字母的另一种切法。
            // 以前和所有留下的整句比，kalideyuebuduole 留了把 yue 当成 ye 的「卡里的也不多了」，就当已经有别的切法了，
            // 「卡里的余额不多了」（yu e）一条都不留；wokuaichila 留了把 la 补成 lai 的「我快吃来」，「我酷爱吃辣」也是
            let best_sentence = kept.iter().find(|k| is_sentence(k));
            let mut typed_cuts = kept.iter().filter(|k| is_sentence(k) && exact(k)).map(|k| &k.pinyin);
            let typed_cut = typed_cuts.next();
            let alt_segmentation = long_input
                && !first
                && !alt_segmentation_kept
                && exact(&c)
                && typed_cut.is_some_and(|cut| *cut != c.pinyin && typed_cuts.all(|p| p == cut))
                && best_sentence.is_some_and(|best| best.score - c.score <= ALT_SEGMENTATION_MARGIN);
            if alt_segmentation && (over_cap || tail_blocked) {
                alt_segmentation_kept = true;
                kept.push(c);
                continue;
            }
            if !first && !tail_blocked && over_cap && spare_exact {
                spare = Some(c);
                continue;
            }
            if !first && (over_cap || tail_blocked) {
                if tail_blocked && long_input && exact(&c) && blocked_tail.is_none() {
                    blocked_tail = Some(c);
                }
                continue;
            }
            tails += usize::from(tail_of_kept);
            if !tail_of_kept {
                sentences += 1;
                typed_sentences += usize::from(typed(&c));
            }
        }
        kept.push(c);
    }
    // 只差最后一个字被挡掉的整句里分数最高的那条，比留下的某条开头就不一样的整句高出 CLOSE_SENTENCE_MARGIN 以上时，
    // 换掉其中分数最低的那条，放在它原来的位置上，别的候选不动、条数不变。开头就不一样的整句前 3 条不看分差，只差最后一个字的
    // 却要分数接近才留：xintongshijintiandiyitianruzhibaodao（带模型）的「入职报到」只比「入职报道」低 7.4 分，被挡掉了，
    // 留下的「乳汁报道」「如指报道」却低 18、20 分。
    // 已经多留了一条只差最后一个字的就不换：还是最多多留一条，不成片出现（横向候选词 / 横向候选此 / 横向候选次；
    // womenyongkaiyuanmoxingzuoweitiao 留了「作为调」以后，被挡掉的「作为跳」只比要的「做微调」高 0.1）。
    // 差得不多的不换：开头不一样的那条更值钱（最后一个字错了，选句首词再补一个字就改过来了，开头错了得一段一段重选）。
    // 切法和第一条不一样的不换（wokuaichila 的「我酷爱吃辣」，wo ku ai），用户选过的不换。
    // 也不按分数插到前面去，免得把后面要的挤到下一位
    if let Some(tail) = blocked_tail.filter(|_| tails == 0) {
        let best = kept.iter().position(|k| is_sentence(k));
        let best_pinyin = best.map(|i| kept[i].pinyin.clone());
        let replaceable = |i: usize| {
            let k = &kept[i];
            i > 0
                && Some(i) != best
                && is_sentence(k)
                && exact(k)
                && k.features.history_use_count == 0.0
                && tail.score - k.score > CLOSE_SENTENCE_MARGIN
                && best_pinyin.as_deref() == Some(k.pinyin.as_str())
                && !kept[..i].iter().any(|j| differs_only_at_tail(&j.text, &k.text))
        };
        if let Some(i) = (0..kept.len()).rev().find(|&i| replaceable(i)) {
            kept[i] = tail;
        }
    }

    // 同字时留照着打的那条：lingjias 的句首词「凌驾」（ling jia，s 留着接着打）和把 s 当成多按的键纠出来的整词
    // 「凌驾」字一样，以前留的是纠错的整词（排在句首单字后面），照着打的句首词被它去重掉了，选它还会把刚打的 s 吞掉。
    // 排第一的那条不动：它是纠错的时（chaoxik 的「抄袭」、nihaoo 的「你好」，纠了以后音节更少）就是正经候选
    let mut index = 0usize;
    kept.retain(|r| {
        index += 1;
        index == 1
            || r.features.typo_count == 0.0
            || !prefix
                .iter()
                .any(|p| p.features.typo_count == 0.0 && p.text == r.text)
    });
    let mut seen: HashMap<String, ()> = HashMap::new();
    let prefix: Vec<Candidate> = prefix
        .into_iter()
        .filter(|p| !kept.iter().chain(&spare).any(|r| r.text == p.text))
        .filter(|p| seen.insert(p.text.clone(), ()).is_none())
        .collect();

    // 排第一的没纠错时，纠错出来的整句/整词放到句首词后面：`bujianyi` 打的就是
    // 不建议，「古剑一」（b 当 g）不该排在「不见」前面
    let exact_first = kept.first().is_some_and(|c| c.features.typo <= 0.0);
    let (mut kept, mut corrected): (Vec<Candidate>, Vec<Candidate>) = if exact_first {
        kept.into_iter().partition(|c| c.features.typo <= 0.0)
    } else {
        (kept, Vec::new())
    };
    // 但第一名只是硬凑的整句（tianqu -> 天 | 去，gongtongjingu -> 共同 | 筋骨），而纠一处错就是个词（天气、共同进步）时，
    // 这个词放第二位（长输入在句首词后面）：打的多半是这个词，只是按错了一个键。
    // 硬凑的：全是单字，或者字连起来不是常用词（[`is_word_composition`]）。以前只认全是单字的，「共同 | 筋骨」这种
    // 带多字词的不算，纠错的整词排在所有单字后面，常用词打错一个键常常第一页没有
    let weak_top = kept.first().is_some_and(|c| {
        is_sentence(c)
            && c.features.history_use_count == 0.0
            && (c.words.iter().all(|w| w.pinyin.split_whitespace().count() == 1) || !is_word_composition(c))
    });
    if weak_top {
        let top = kept[0].score;
        let found = corrected.iter().position(|c| {
            c.words.len() == 1 && c.features.typo_count == 1.0 && top - c.score <= TYPO_WORD_GAP
        });
        if let Some(i) = found {
            let word = corrected.remove(i);
            // 打全了、够常用的整词不让纠错的压在前面（纠错只能「加」候选）：biya 第一个是拼出来的「比 | 亚」
            // （词库里「比亚」2630，比「比呀」常用，[`protect_exact_input`] 不挪它），纠错的「不要」放在打全了的「比呀」后面
            let exact_word = |c: &Candidate| {
                c.words.len() == 1
                    && c.words[0].known
                    && c.features.typo_count == 0.0
                    && c.features.prefix_completion == 0.0
                    && !c.features.fuzzy
                    && c.words[0].freq >= EXACT_PROTECT_MIN_FREQ
            };
            let at = kept.iter().rposition(exact_word).map_or(1, |j| j + 1).max(1);
            kept.insert(at, word);
        }
    }
    // 第一名是纠错出来的整句时（接着上文打 jidegeimamadadianhu，第一个是「借给妈妈打电话」），它的开头「借给」也是纠错的，
    // 不放到第二位去压照着打的「记得给妈妈打电话」
    let head_corrected = prefix.first().is_some_and(|p| p.features.typo_count > 0.0);
    let long_sentence =
        syllables >= 4 && !head_corrected && kept.first().map(is_sentence).unwrap_or(false);
    let mut merged: Vec<Candidate> =
        Vec::with_capacity(kept.len() + prefix.len() + corrected.len());
    let mut prefix = prefix.into_iter();
    let mut kept = kept.into_iter();
    if long_sentence {
        merged.extend(kept.by_ref().take(1));
        merged.extend(prefix.by_ref().take(1));
    }
    merged.extend(kept);
    merged.extend(prefix);
    merged.extend(spare);
    merged.extend(corrected);
    merged.truncate(max.saturating_sub(raw.len()).max(1));
    for (at, c) in raw {
        let at = at.min(merged.len());
        merged.insert(at, c);
    }
    // 分数改成单调递减，后面再按分数重排（繁体转换）顺序也不变
    for i in 1..merged.len() {
        if merged[i].score >= merged[i - 1].score {
            merged[i].score = merged[i - 1].score - 1e-3;
        }
    }
    *result = merged;
}

/// [`compose_candidates`]：整句比排第一的整词差多少（自然对数）就算硬凑的。
/// 实测 你好 −6.6 vs 泥 | 好 −15.5，电脑 −7.6 vs 点 | 脑 −14.8；整句评测不受影响。
const JUNK_SENTENCE_MARGIN: f64 = 3.0;

/// [`compose_candidates`]：纠一处错得到的词最多比硬凑的第一名差多少，还能排第二。
/// 实测 tianqu：天 | 去 −11.1，天气（纠一处）−15.9，差 4.8。带多字词的硬凑整句（共同 | 筋骨）也用这个：
/// 常用词打错一个键的 3598 条里，6.5 时纠错的词进前三的多 330～361 条；放宽到 10 只再多 13～19 条，
/// 自家评测集前三掉的冷门词（贸易证、造漆厂从第 3 挪到第 4）却从 0～1 条变成 2～5 条。
const TYPO_WORD_GAP: f64 = 6.5;

/// 第一个候选是英文词表里的词（iPhone、hello）时，去掉硬解出来的中文：两处纠错的（屁 | 好呢）、
/// 中间夹着只打了声母的音节的（合理[he l] | 了哦）、全是首字母的好几个词（好恶劣 | 了哦）。返回是不是只剩英文了。
///
/// 正好是一个常用词的不算硬解（henry 的「很容易」hen r y、the 的「他和」t he）：真有人这么打，留在英文后面。
fn drop_forced_chinese(result: &mut Vec<Candidate>) -> bool {
    let english_first = result.len() > 1
        && result
            .first()
            .is_some_and(|c| is_raw_candidate(c) && c.words[0].known);
    if !english_first {
        return false;
    }
    result.retain(|c| {
        let common_word = word_freq(c).is_some_and(|f| f >= COMMON_ABBREV_FREQ);
        let squeezed = is_squeezed_jianpin(c) && abbrev_before_last(c) && !common_word;
        is_raw_candidate(c) || !(c.features.typo_count >= 2.0 || squeezed)
    });
    result.len() == 1
}

/// [`Engine::fuzzy_fallback`]：模糊音读出的词要比精确读音的第一名高出多少（自然对数）才给出来。
/// 没有上文、照着打的读法里有常用整词时不用高出，比那个词分高就行（兜底的词排在它后面，只是加一个候选）。
const FUZZY_FALLBACK_LEAD: f64 = 2.0;

/// [`Engine::fuzzy_fallback`]：模糊音关着时兜底，每用一处模糊音多出的代价。
/// 比开着时（[`EngineConfig::fuzzy_penalty`]）重：没开模糊音的人分得清这几组音，打出来的读音多半就是想要的，
/// 只在按模糊音读是个常用得多的词时才补（yingai -> 应该）。兜底的门槛是按这个值和加满的句首分一起定的。
const FUZZY_FALLBACK_PENALTY: f64 = 2.5;

/// 只走精确全拼边（不纠错、不补全、不带儿化）、最多 depth 个音节的切法，最多 8 种。
fn exact_segmentations(
    graph: &SyllableGraph,
    pos: usize,
    depth: usize,
    path: &mut Vec<crate::graph::Edge>,
    out: &mut Vec<Vec<crate::graph::Edge>>,
) {
    if pos == graph.len() {
        out.push(path.clone());
        return;
    }
    if depth == 0 || out.len() >= 8 {
        return;
    }
    for edge in graph.edges_from(pos) {
        let plain = matches!(edge.kind, crate::graph::EdgeKind::Full { erhua: false, .. });
        if edge.typo || edge.completion > 0 || !plain {
            continue;
        }
        path.push(*edge);
        exact_segmentations(graph, edge.end, depth - 1, path, out);
        path.pop();
    }
}

fn dedupe_by_text(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut best: HashMap<String, Candidate> = HashMap::new();
    for mut candidate in candidates {
        match best.entry(candidate.text.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) => {
                // 读音一样、切法不一样：有一种切法是整词就算（见 [`word_freq`]）
                if candidate.pinyin == slot.get().pinyin {
                    let freq = word_freq(&candidate).or(word_freq(slot.get()));
                    candidate.features.word_freq = freq;
                    slot.get_mut().features.word_freq = freq;
                }
                if candidate.score > slot.get().score {
                    slot.insert(candidate);
                }
            }
        }
    }
    best.into_values().collect()
}

/// 这个候选的字连起来就是词库里的一个词时的词频，不是词为 None。几个词拼的也算：nanrd 的「男人 | 的」，
/// 词库里有「男人的」，只是拼起来的分更高（[`BeamPath::word_freq`]）。
fn word_freq(c: &Candidate) -> Option<f64> {
    match c.words.as_slice() {
        [w] if w.known => Some(w.freq),
        _ => c.features.word_freq,
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::MemoryLexicon;
    use crate::lm::BigramLm;

    fn engine(tsv: &str) -> Engine {
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        Engine::new(lexicon, lm)
    }

    fn default_engine() -> Engine {
        engine(concat!(
            "xian\t先\t1000\n",
            "xi an\t西安\t500\n",
            "xi\t西\t400\n",
            "an\t安\t300\n",
            "zhong guo\t中国\t800\n",
            "ni hao\t你好\t100000\n",
            "hua r\t花儿\t100\n",
        ))
    }

    #[test]
    fn history_boosts_selection() {
        let e = engine("shi\t是\t900\nshi\t事\t800\n");
        let first = e.input_at("shi", 1_000_000);
        assert_eq!(first[0].text, "是", "默认按频次");

        for i in 0..5 {
            e.record_selection_at("事", 1_000_000 + i);
        }
        assert_eq!(e.history_count("事"), 5);

        let after = e.input_at("shi", 1_000_100);
        assert_eq!(
            after[0].text,
            "事",
            "选过多次的词应当排到前面: {:?}",
            after.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn history_weight_scales_only_user_habit() {
        let build = |weight: f32| {
            let lexicon: Arc<dyn Lexicon> = Arc::new(
                MemoryLexicon::from_tsv_str("shu\t数\t900000\nshu\t树\t28000\n").unwrap(),
            );
            let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
            let e = Engine::new(lexicon, lm).with_config(EngineConfig {
                auto_learn: false,
                history_weight: weight,
                ..EngineConfig::default()
            });
            for _ in 0..13 {
                e.record_selection_at("数", 1_000);
            }
            for _ in 0..15 {
                e.record_selection_at("树", 1_000);
            }
            e
        };
        let texts = |e: &Engine| -> Vec<String> {
            e.input_at("shu", 1_000).into_iter().map(|c| c.text).collect()
        };
        assert_eq!(texts(&build(1.0))[0], "数", "默认权重和以前一样，基础词频差 32 倍时仍是「数」在前");
        assert_eq!(texts(&build(0.0))[0], "数", "权重 0 不按选过的词提前");
        assert_eq!(
            texts(&build(0.0)),
            texts(&{
                let lexicon: Arc<dyn Lexicon> = Arc::new(
                    MemoryLexicon::from_tsv_str("shu\t数\t900000\nshu\t树\t28000\n").unwrap(),
                );
                let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
                Engine::new(lexicon, lm).with_config(EngineConfig {
                    auto_learn: false,
                    history_weight: 0.0,
                    ..EngineConfig::default()
                })
            }),
            "权重 0 时选过和没选过排法一样"
        );
        assert_eq!(texts(&build(10.0))[0], "树", "权重拉满时用户常选的「树」压过 32 倍基础词频差");

        let mut e = build(1.0);
        e.set_history_weight(10.0);
        assert_eq!(texts(&e)[0], "树", "set_history_weight 改完马上生效");
        e.set_history_weight(-1.0);
        assert_eq!(e.config().history_weight, 0.0);
        e.set_history_weight(f32::NAN);
        assert_eq!(e.config().history_weight, 1.0);
    }

    #[test]
    fn all_picked_chars_follow_the_first_candidate() {
        let e = engine(concat!(
            "ma\t吗\t100000\n",
            "ma\t麻\t50000\n",
            "ma\t骂\t1\n",
            "ma\t马\t1\n",
            "ma\t妈\t1\n",
        ));
        assert_eq!(
            e.input_at("ma", 1_000_000)[0].text,
            "吗",
            "没选过时按词频"
        );
        // 粤语用户常选的几个生僻字各选几次：都要排到第一页，不只提最常选的那个
        e.record_selection_at("马", 1_000_001);
        e.record_selection_at("妈", 1_000_002);
        e.record_selection_at("妈", 1_000_003);
        e.record_selection_at("骂", 1_000_004);
        e.record_selection_at("骂", 1_000_005);
        e.record_selection_at("骂", 1_000_006);
        let after = e.input_at("ma", 1_000_100);
        let texts: Vec<&str> = after.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            &texts[..4],
            &["吗", "骂", "妈", "马"],
            "选过的字按次数排在第一个候选后面: {texts:?}"
        );
    }

    #[test]
    fn picked_chars_are_capped_and_decay() {
        let e = engine(concat!(
            "ma\t吗\t100000\n",
            "ma\t麻\t50000\n",
            "ma\t嘛\t40000\n",
            "ma\t骂\t1\n",
            "ma\t马\t1\n",
            "ma\t妈\t1\n",
            "ma\t蚂\t1\n",
            "ma\t玛\t1\n",
        ));
        let day = 24 * 3600 * 1000;
        // 五个生僻字各选几次：只提热度最高的三个，常用的「麻」「嘛」不被挤到后面
        for (i, (ch, n)) in [("骂", 5), ("马", 4), ("妈", 3), ("蚂", 2), ("玛", 2)]
            .into_iter()
            .enumerate()
        {
            for k in 0..n {
                e.record_selection_at(ch, (i * 10 + k) as u64);
            }
        }
        let texts: Vec<String> = e.input_at("ma", 100).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..6], &["吗", "骂", "马", "妈", "麻", "嘛"], "{texts:?}");
        // 误选一次的字：一个半月以后热度不到半次，不再提前
        let e = engine("ma\t吗\t100000\nma\t麻\t50000\nma\t嘛\t40000\nma\t骂\t1\n");
        e.record_selection_at("骂", 0);
        let texts: Vec<String> = e.input_at("ma", day).into_iter().map(|c| c.text).collect();
        assert_eq!(texts[1], "骂", "刚选过的提前: {texts:?}");
        let texts: Vec<String> = e.input_at("ma", 45 * day).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..3], &["吗", "麻", "嘛"], "一个半月以后回到原位: {texts:?}");
    }

    #[test]
    fn picked_word_still_first_when_a_char_is_picked_more() {
        // 「先」最常用，选过的「鲜」（选得比「西安」多）排第二，选过的词「西安」照样排第一
        let e = engine("xian\t先\t100000\nxian\t线\t50000\nxi an\t西安\t500\nxian\t鲜\t1\n");
        for t in 0..3 {
            e.record_selection_at("鲜", t);
        }
        e.record_selection_at("西安", 10);
        e.record_selection_at("西安", 11);
        let texts: Vec<String> = e.input_at("xian", 100).into_iter().map(|c| c.text).collect();
        assert_eq!(&texts[..3], &["西安", "鲜", "先"], "{texts:?}");
    }

    #[test]
    fn old_selection_still_ranks_above_unused_word() {
        // 以前的历史特征按 ln(1+秒) 扣分：一天前选过的词反而排在没选过的后面
        let e = engine("shi\t是\t900\nshi\t事\t800\n");
        e.record_selection_at("事", 0);
        e.record_selection_at("事", 1);
        let day = 24 * 3600 * 1000;
        let after = e.input_at("shi", day);
        assert_eq!(
            after[0].text,
            "事",
            "{:?}",
            after.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        // 半年不用就退回去
        let later = e.input_at("shi", 180 * day);
        assert_eq!(later[0].text, "是");
    }

    #[test]
    fn custom_words_rank_first_and_reload_replaces() {
        let e = engine(concat!(
            "ni hao\t你好\t332885\n",
            "zhang san\t张三\t20000\n",
            "zhang\t张\t500000\n",
            "san\t三\t500000\n",
        ));
        e.lexicon()
            .set_custom_tsv("# 注释\nni hao\t妮好\nwo de you xiang\t我的邮箱\nbad xx\t坏\n");
        assert_eq!(e.lexicon().custom_words().len(), 2, "不合法的拼音跳过");
        assert_eq!(e.input_at("nihao", 1)[0].text, "妮好");
        assert_eq!(e.input_at("wodeyouxiang", 1)[0].text, "我的邮箱");
        // 自定义词不进用户词库，保存时不会写出去
        assert!(e.user_words().is_empty());

        e.lexicon().set_custom_tsv("zhang san\t章三\n");
        assert_eq!(e.input_at("nihao", 1)[0].text, "你好", "旧的自定义词去掉了");
        assert_eq!(e.input_at("zhangsan", 1)[0].text, "章三");
        e.lexicon().set_custom_tsv("");
        assert_eq!(e.input_at("zhangsan", 1)[0].text, "张三");
    }

    #[test]
    fn learned_pair_fixes_homophone_inside_sentence() {
        let e = engine(concat!(
            "wo men\t我们\t900000\n",
            "zai\t在\t900000\n",
            "zai\t再\t300000\n",
            "tao lun\t讨论\t50000\n",
        ));
        let first = e.input_at("womenzaitaolun", 10);
        assert_eq!(first[0].text, "我们在讨论", "没学之前按词频");
        // 用户一段一段选出「我们再讨论」：我们 -> 再 -> 讨论
        e.set_context("");
        e.record_selection_at("我们", 10);
        e.set_context("我们");
        e.input_at("zaitaolun", 10);
        e.record_selection_at("再", 11);
        e.set_context("我们再");
        e.input_at("taolun", 11);
        e.record_selection_at("讨论", 12);
        e.set_context("");

        let after = e.input_at("womenzaitaolun", 20);
        assert_eq!(
            after[0].text,
            "我们再讨论",
            "{:?}",
            after.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn previous_commit_is_context_for_next_word() {
        let e = engine("zai\t在\t900000\nzai\t再\t300000\nhui tou\t回头\t1000\nhui\t回\t1000\n");
        // 上一次上屏的是「回头」，这次打 zai：学过「回头 -> 再」以后排第一
        e.input_at("huitou", 1);
        e.record_selection_at("回头", 1);
        e.set_context("回头");
        e.input_at("zai", 1);
        e.record_selection_at("再", 2);

        e.set_context("回头");
        e.input_at("huitou", 3);
        e.record_selection_at("回头", 3);
        let with_context = e.input_at("zai", 4);
        assert_eq!(with_context[0].text, "再");

        // 光标前不是「回头」时不受影响（「再」本身选过一次，热度还在，所以换个更远的时间）
        e.set_context("别的");
        let without = e.input_at("zai", 4 + 365 * 24 * 3600 * 1000);
        assert_eq!(without[0].text, "在");
    }

    #[test]
    fn history_survives_save_and_load() {
        let tsv = "shi\t是\t900\nshi\t事\t800\n";
        let e = engine(tsv);
        e.record_selection_at("事", now_ms());
        let dir = std::env::temp_dir().join(format!("wowtype-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        e.save_history(&path).unwrap();

        let fresh = engine(tsv);
        assert!(fresh.load_history(&path).unwrap() >= 1);
        assert_eq!(fresh.input("shi")[0].text, "事");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rare_chars_listed_last_and_never_in_sentences() {
        // 频次小于 1 的单字是大字表补进来的（tools/rime2tsv.py --extra-chars）：
        // 一个音节的字要全列出来，但只排在最后，也不拿来组句
        let mut e = engine(concat!(
            "shi\t是\t9000\nshi\t十\t8000\nshi\t时\t7000\n",
            "shi shi\t事实\t5000\n",
            "shi\t𠯜\t0.7\nshi\t䊓\t0.8\nshi\t戠\t0.9\n",
        ));
        e.set_max_candidates(1000);
        // 默认不列扩展 B 区以后的字（常见字体显示成方块），基本区、扩展 A 照常
        let texts: Vec<String> = e.input("shi").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t == "𠯜"), "{texts:?}");
        assert!(
            texts.iter().any(|t| t == "䊓") && texts.iter().any(|t| t == "戠"),
            "{texts:?}"
        );

        e.set_rare_ext_chars(true);
        let list = e.input("shi");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"是"), "{texts:?}");
        let at = |t: &str| texts.iter().position(|x| *x == t);
        for ch in ["是", "十", "时", "戠", "䊓", "𠯜"] {
            assert!(at(ch).is_some(), "{ch} 要列出来：{texts:?}");
        }
        assert!(at("时") < at("戠"), "常用字在前：{texts:?}");
        assert!(
            at("戠") < at("䊓") && at("䊓") < at("𠯜"),
            "基本区、扩展 A、扩展 B：{texts:?}"
        );

        let list = e.input("shishi");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"事实"), "{texts:?}");
        let rare = ['𠯜', '䊓', '戠'];
        for c in &list {
            if c.text.chars().count() > 1 {
                assert!(
                    !c.text.chars().any(|ch| rare.contains(&ch)),
                    "整句不用生僻字：{texts:?}"
                );
            }
        }
        assert!(texts.contains(&"𠯜"), "第一个音节的字也要列全：{texts:?}");

        // 简拼不带生僻字
        let texts: Vec<String> = e.input("sh").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t == "𠯜"), "{texts:?}");
    }

    #[test]
    fn listed_only_words_never_in_sentences() {
        // 频次不到 1 的词（万象补的漏收读音：「不情愿地」读 de）和生僻字一样只列出来：整个输入正好是它、
        // 或者打的是它开头的长句时照样列，整句里不拿它凑。以前「不情愿地接受」就是拿它凑的：束搜索里
        // 同一串字只留一条路径，词级语言模型不认识它、不扣搭配分，整句里的「不情愿 | 地」常被它换掉，
        // 带模型时再一算分就挤出去了（万象 lileibuqingyuandetongyile 第四个「李磊不情愿地同意了」没了）
        let mut e = engine(concat!(
            "bu qing yuan\t不情愿\t5000\nde\t的\t90000\n",
            "jie shou\t接受\t8000\nbu qing yuan de\t不情愿地\t0.9\n",
        ));
        e.set_max_candidates(100);
        let texts: Vec<String> = e.input("buqingyuande").into_iter().map(|c| c.text).collect();
        assert!(
            texts.iter().take(3).any(|t| t == "不情愿地"),
            "单打要列出来：{texts:?}"
        );
        let list = e.input("buqingyuandejieshou");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first(), Some(&"不情愿的接受"), "{texts:?}");
        assert!(!texts.contains(&"不情愿地接受"), "整句不拿它凑：{texts:?}");
        assert!(texts.contains(&"不情愿地"), "句首词照样列：{texts:?}");
    }

    #[test]
    fn model_unknown_char_alone_is_not_preferred() {
        // 字级模型不认识的字共用一个 <unk>。这个测试模型每一步都更看好 <unk>（比认识的字高 6），
        // 拿它直接当「下一个是丨」，接着上文打 gun 时「丨」就排到「滚」前面了（万象「赶紧回丨」）
        let e = engine("gun\t滚\t3000\ngun\t丨\t1000\n");
        let model = nnlm::Nnlm::from_bytes(&nnlm::fixed_wtnn(&['滚', '回'], 6.0)).unwrap();
        e.set_nnlm(Some(Arc::new(model)));
        e.set_context("赶紧回");
        let texts: Vec<String> = e.input("gun").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("滚"), "{texts:?}");
    }

    #[test]
    fn model_unknown_char_inside_word_is_not_penalized() {
        // 多字词里的不认识的字是哪个字由词库定了，模型说「这儿是个冷僻字」不另扣：
        // 测试模型更看好 <unk>，词频一样的「绗缝」（绗 不认识）照旧排在「行风」前面
        let e = engine("hang feng\t行风\t1000\nhang feng\t绗缝\t1000\n");
        let model = nnlm::Nnlm::from_bytes(&nnlm::fixed_wtnn(&['行', '风', '缝'], 6.0)).unwrap();
        e.set_nnlm(Some(Arc::new(model)));
        e.set_context("他们在做");
        let texts: Vec<String> = e.input("hangfeng").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("绗缝"), "{texts:?}");
    }

    #[test]
    fn ext_chars_hidden_by_char_not_by_freq() {
        // 通用规范汉字表里的扩展区字（𬭩）照常出；别的扩展区单字不管频次多少都藏（万象词库
        // 把它们记成普通单字）；含这些字的词不受影响
        let mut e = engine(concat!(
            "yang\t氧\t9000\nyang\t𬭩\t0.7\nyang\t𪦲\t600\n",
            "an kang\t𩽾𩾌\t50\n",
        ));
        e.set_max_candidates(100);
        let texts: Vec<String> = e.input("yang").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "𬭩"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "𪦲"), "{texts:?}");
        let texts: Vec<String> = e.input("ankang").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("𩽾𩾌"), "{texts:?}");
        e.set_rare_ext_chars(true);
        let texts: Vec<String> = e.input("yang").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "𪦲"), "{texts:?}");
    }

    #[test]
    fn lookup_common_drops_listed_only_entries() {
        let lex = MemoryLexicon::from_tsv_str(
            "shi\t是\t9000\nshi\t𬤊\t0.7\nshi shi\t实施\t300\nshi shi\t事实\t0.5\n",
        )
        .unwrap();
        let shi = crate::syllable::id_of("shi").unwrap();
        let q = [SyllableQuery::Full {
            id: shi,
            erhua: false,
        }];
        let all: Vec<String> = lex.lookup(&q).into_iter().map(|e| e.word).collect();
        let common: Vec<String> = lex.lookup_common(&q).into_iter().map(|e| e.word).collect();
        assert_eq!(all, ["是", "𬤊"]);
        assert_eq!(common, ["是"]);
        // 词也一样：频次不到 1 的只列出来，不拿来组句（见 listed_only_words_never_in_sentences）
        let two_all: Vec<String> = lex
            .lookup(&[q[0], q[0]])
            .into_iter()
            .map(|e| e.word)
            .collect();
        let two: Vec<String> = lex
            .lookup_common(&[q[0], q[0]])
            .into_iter()
            .map(|e| e.word)
            .collect();
        assert_eq!(two_all, ["实施", "事实"]);
        assert_eq!(two, ["实施"]);
    }

    #[test]
    fn other_split_heads_come_before_chars() {
        // houxuanci 也能切成 hou xu | an ci：「后续」排在生僻字前面（常用字之后）
        let mut e = engine(concat!(
            "hou xuan ci\t候选词\t3000\nhou xuan\t候选\t4000\n",
            "hou xu\t后续\t3000\nan\t按\t5000\n",
            "hou\t后\t9000\nhou\t侯\t300\nhou\t㕈\t0.8\n",
            "xuan\t选\t8000\nci\t此\t90000\nci\t词\t70000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("houxuanci");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        assert!(at("后续").is_some(), "{texts:?}");
        assert!(at("后续") < at("㕈"), "{texts:?}");
        assert!(at("候选") < at("后续"), "正常切分的词在前：{texts:?}");
    }

    #[test]
    fn first_syllable_chars_come_before_other_splits() {
        // linglianjie：输入框里切的是 ling'lian'jie。第一页放不下的 ling 的常用字（零）要排在
        // 换一种切法的词（ling li | an jie 的「凌厉」）前面；li | ng lian jie 不算一种切法
        let mut e = engine(concat!(
            "ling\t令\t9000\nling\t灵\t8000\nling\t领\t7000\nling\t另\t6000\n",
            "ling\t凌\t5000\nling\t玲\t4000\nling\t零\t3000\nling\t龄\t2000\n",
            "ling\t㖫\t0.8\n",
            "ling li\t凌厉\t3000\nling li\t伶俐\t2000\n",
            "li\t里\t90000\nli\t力\t80000\nng\t嗯\t5000\n",
            "lian jie\t连接\t5000\nlian\t连\t5000\njie\t接\t5000\nan\t按\t5000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("linglianjie");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        for common in ["零", "龄"] {
            assert!(at(common).is_some(), "{texts:?}");
            assert!(at(common) < at("凌厉"), "{common} 应在换切法的词前面：{texts:?}");
        }
        assert!(at("凌厉").is_some() && at("伶俐").is_some(), "{texts:?}");
        assert!(at("凌厉") < at("㖫"), "换切法的词在生僻字前面：{texts:?}");
        assert!(at("里").is_none() && at("力").is_none(), "li | ng… 不是一种切法：{texts:?}");
    }

    #[test]
    fn other_split_chars_come_last() {
        // fangan 也能切成 fan | gan：「反」排在 fang 的所有单字（包括生僻字）后面
        let mut e = engine(concat!(
            "fang an\t方案\t9000\n",
            "fang\t放\t9000\nfang\t方\t8000\nfang\t房\t7000\nfang\t防\t6000\n",
            "fang\t访\t5000\nfang\t仿\t4000\nfang\t纺\t3000\nfang\t㑂\t0.8\n",
            "fan\t反\t90000\ngan\t干\t9000\nan\t按\t5000\n",
        ));
        e.set_max_candidates(1000);
        let list = e.input("fangan");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let at = |t: &str| texts.iter().position(|x| *x == t);
        assert!(at("反").is_some(), "换切法的单字还在：{texts:?}");
        assert!(at("纺") < at("反"), "{texts:?}");
        assert!(at("㑂") < at("反"), "{texts:?}");
    }

    #[test]
    fn long_input_keeps_few_sentences_then_words_and_chars() {
        let e = engine(concat!(
            "heng xiang\t横向\t5000\n",
            "hou xuan ci\t候选词\t3000\n",
            "hou xuan\t候选\t4000\n",
            "heng\t横\t3000\nheng\t恒\t2000\nheng\t衡\t1000\n",
            "ci\t此\t90000\nci\t次\t80000\nci\t词\t70000\nci\t刺\t20000\n",
            "xiang\t向\t5000\nhou\t后\t9000\nxuan\t选\t8000\n",
        ));
        let list = e.input("hengxianghouxuanci");
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        let sentences = list
            .iter()
            .filter(|c| c.words.len() >= 2 && c.consumed == 18)
            .count();
        assert!(sentences <= 4, "整句最多 3 个，再加一条只差最后一个字的：{texts:?}");
        // 只差最后一个字的整句最多再留一条（四个音节以上、分数接近的，CLOSE_SENTENCE_MARGIN），不成片出现；它不占整句名额
        let tail_variants = texts
            .iter()
            .filter(|t| t.starts_with("横向候选") && t.chars().count() == 5)
            .count();
        assert_eq!(tail_variants, 2, "{texts:?}");
        assert!(texts.contains(&"横向"), "{texts:?}");
        assert!(texts.contains(&"横"), "后面要有单字：{texts:?}");
        let word = texts.iter().position(|t| *t == "横向").unwrap();
        let single = texts.iter().position(|t| *t == "横").unwrap();
        assert!(word < single, "词在单字前面：{texts:?}");
    }

    #[test]
    fn sentence_head_is_offered_for_long_input() {
        let e = engine(concat!(
            "wo\t我\t900000\n",
            "jin tian\t今天\t100000\n",
            "wan shang\t晚上\t100000\n",
            "yao\t要\t500000\n",
            "jia ban\t加班\t20000\n",
            "jia ban\t甲板\t19000\n",
        ));
        let list = e.input("wojintianwanshangyaojiaban");
        let head = list
            .iter()
            .find(|c| c.text == "我今天晚上要")
            .unwrap_or_else(|| panic!("{:?}", list.iter().map(|c| &c.text).collect::<Vec<_>>()));
        assert_eq!(head.consumed, "wojintianwanshangyao".len());
    }

    /// 模拟词级 LM 的句首（`<s>`）分：只给「何」一个很大的提升。
    struct SentenceStartBoost;

    impl LanguageModel for SentenceStartBoost {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            if prev.is_none() && cur == "何" {
                5.0
            } else {
                0.0
            }
        }
    }

    #[test]
    fn single_syllable_candidates_follow_word_frequency() {
        // 打 he 时「和」比「何」常用，句首 LM 分不该把「何」抬上来。
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("he\t和\t100000\nhe\t何\t10000\nhe\t合\t1000\n").unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(SentenceStartBoost));
        let texts: Vec<String> = e.input("he").into_iter().map(|c| c.text).collect();
        let at = |word: &str| texts.iter().position(|t| t == word);
        assert_eq!(texts.first().map(String::as_str), Some("和"), "{texts:?}");
        assert!(at("何") < at("合"), "{texts:?}");
    }

    #[test]
    fn single_syllable_ranking_ignores_lm_weight() {
        // 句首分加的时候乘了 lm_weight，减的时候也要乘同一个数：不管权重多少，
        // 单音节的候选和分数都只看字频（#200 按长度调权重时减的是没乘系数的，shi 的「十」掉到第 9）
        let ranked = |lm_weight: f64| {
            let lexicon: Arc<dyn Lexicon> = Arc::new(
                MemoryLexicon::from_tsv_str("he\t和\t100000\nhe\t何\t10000\nhe\t合\t1000\n")
                    .unwrap(),
            );
            let mut config = EngineConfig::default();
            config.beam.lm_weight = lm_weight;
            Engine::new(lexicon, Arc::new(SentenceStartBoost))
                .with_config(config)
                .input("he")
                .into_iter()
                .map(|c| (c.text, c.score))
                .collect::<Vec<_>>()
        };
        let reference = ranked(1.0);
        for lm_weight in [0.5, 0.7, 1.5] {
            let got = ranked(lm_weight);
            let texts = |r: &[(String, f64)]| r.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
            assert_eq!(texts(&got), texts(&reference), "lm_weight {lm_weight}");
            for (a, b) in got.iter().zip(&reference) {
                assert!((a.1 - b.1).abs() < 1e-9, "lm_weight {lm_weight}: {a:?} vs {b:?}");
            }
        }
    }

    /// 模拟词级 LM 的句首分：「时候」很少放在句首，「事后」常放在句首，生僻的「视候」从没放在句首。
    struct SentenceStartScores;

    impl LanguageModel for SentenceStartScores {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            match (prev, cur) {
                (None, "时候") => -3.5,
                (None, "事后") => 1.05,
                (None, "视候") => -4.2,
                (None, "是哒") => 1.78,
                (None, "十大") => -0.47,
                _ => 0.0,
            }
        }
    }

    #[test]
    fn whole_words_without_context_are_not_scored_as_sentence_starts() {
        let first = |tsv: &str| {
            let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap());
            let e = Engine::new(lexicon, Arc::new(SentenceStartScores));
            let texts = e.input("shihou").into_iter().map(|c| c.text).collect::<Vec<_>>();
            (texts[0].clone(), texts)
        };
        // 没有上文不等于在句首：「时候」很少放在句首、扣 3.5，词频少十几倍的「事后」（+1.05）以前排第一
        let (top, all) = first("shi hou\t时候\t3640968\nshi hou\t事后\t199970\n");
        assert_eq!(top, "时候", "{all:?}");
        // 常放在句首的照样加：词频差不多时它排前面
        let (top, all) = first("shi hou\t时候\t3640968\nshi hou\t事后\t3000000\n");
        assert_eq!(top, "事后", "{all:?}");
        // 生僻词（不到 EXACT_PROTECT_MIN_FREQ）从没放在句首照样扣：「视候」词频是「事后」的三倍，还是排后面
        let (top, all) = first("shi hou\t视候\t900\nshi hou\t事后\t300\n");
        assert_eq!(top, "事后", "{all:?}");

        // 加分封顶（SENTENCE_START_BOOST_CAP）：常放在句首的「是哒」（+1.78）只在词频差不多时排前面，
        // 「十大」常用三倍就是「十大」第一（不封顶的话 +1.78 抵得过五倍多的词频）
        let shida = |tsv: &str| {
            let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap());
            let e = Engine::new(lexicon, Arc::new(SentenceStartScores));
            e.input("shida").into_iter().map(|c| c.text).collect::<Vec<_>>()
        };
        let all = shida("shi da\t十大\t300000\nshi da\t是哒\t100000\n");
        assert_eq!(all[0], "十大", "{all:?}");
        let all = shida("shi da\t十大\t120000\nshi da\t是哒\t100000\n");
        assert_eq!(all[0], "是哒", "{all:?}");
    }

    /// 句首分各不一样：有的字常放在句首，有的从没见过。
    struct VariedStartScores;

    impl LanguageModel for VariedStartScores {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            match (prev, cur.chars().next()) {
                (None, Some(c)) => -0.123 - 0.0371 * f64::from(u32::from(c) % 97),
                _ => 0.0,
            }
        }
    }

    #[test]
    fn equal_frequency_chars_tie_exactly_and_keep_their_order() {
        // 万象 can 的「傪」「掺」词频都是 998。没有上文时单字不算句首分，词频一样的字分数应该一模一样，
        // 排序时按字面排（后面再按这个先后一个比一个低 0.001）。以前在总分上把句首分加了又减，剩下最后一位的
        // 误差，先后看误差：在 chan 下选几次「掺」，总词频变了、误差跟着变，打 can 时「掺」就跑到「傪」前面去了
        // （不变量 learned-other-reading）。
        let same = ["傪", "掺", "儏", "湌", "澯", "飡", "叅", "憯", "喰", "䅟", "黪", "骖"];
        let mut tsv = String::from("can\t参\t51355\nchan\t掺\t3044\nxian\t掺\t3323\nwo\t我\t900000\n");
        for c in same {
            tsv.push_str(&format!("can\t{c}\t998\n"));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let config = EngineConfig {
            max_candidates: 100,
            ..EngineConfig::default()
        };
        let e = Engine::new(lexicon, Arc::new(VariedStartScores)).with_config(config);
        let group = |e: &Engine| {
            e.set_context("");
            let cands = e.input("can");
            let group: Vec<(String, f64)> = cands
                .into_iter()
                .filter(|c| same.contains(&c.text.as_str()) && c.pinyin == "can")
                .map(|c| (c.text, c.score))
                .collect();
            assert_eq!(group.len(), same.len(), "{group:?}");
            group
        };
        let before = group(&e);
        let mut sorted: Vec<&str> = same.to_vec();
        sorted.sort();
        let texts = |g: &[(String, f64)]| g.iter().map(|c| c.0.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&before), sorted, "一样的分数按字面排：{before:?}");

        for _ in 0..5 {
            e.set_context("");
            e.record_selection("我");
            e.set_context("我");
            e.record_selection_with_pinyin("掺", Some("chan"));
        }
        let after = group(&e);
        assert_eq!(texts(&after), texts(&before), "{after:?}");
    }

    #[test]
    fn single_syllable_keeps_learned_pair_bonus() {
        // 去掉的只是基础模型的句首分：用户在「快」后面选过「乐」，这个搭配加成要留着。
        // 两个引擎都选过一次「乐」（热度一样），只有 a 是在「快」后面选的。
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(
                MemoryLexicon::from_tsv_str("le\t了\t100000\nle\t乐\t10000\n").unwrap(),
            );
            Engine::new(lexicon, Arc::new(SentenceStartBoost))
        };
        // 搭配只认「上一次选的词，且光标前正好以它结尾」，所以先选前一个字
        let pick = |e: &Engine, prev: &str, word: &str| {
            e.set_context("");
            e.record_selection(prev);
            e.set_context(prev);
            e.record_selection(word);
        };
        let (a, b) = (make(), make());
        pick(&a, "快", "乐");
        pick(&b, "慢", "乐");
        let score = |e: &Engine| {
            e.set_context("");
            e.record_selection("快");
            e.set_context("快");
            e.input("le").into_iter().find(|c| c.text == "乐").map(|c| c.score)
        };
        let (sa, sb) = (score(&a).unwrap(), score(&b).unwrap());
        assert!(sa > sb, "学过的搭配没起作用：{sa} vs {sb}");
    }

    /// 模拟词级 LM 的分词缺口：「我要」是一个词，(我, 要) 从没计过数（回退分 −2.5），
    /// 偶然见过几次的 (我, 腰) 反而有 +1.5。
    struct MergedPairLm;

    impl LanguageModel for MergedPairLm {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            match (prev, cur) {
                (Some("我"), "腰") => 1.5,
                (Some("我"), _) => -2.5,
                _ => 0.0,
            }
        }

        fn knows_word(&self, word: &str) -> Option<bool> {
            Some(matches!(word, "我" | "要" | "腰" | "我要" | "今天"))
        }
    }

    #[test]
    fn domain_lm_replaces_instead_of_stacking() {
        // 领域模型：jin tian 后面接「天」比「田」常见得多
        struct Domain;
        impl LanguageModel for Domain {
            fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
                if prev == Some("今天") && cur == "天" { 2.0 } else { 0.0 }
            }
        }
        let mut e = engine("jin tian\t今天\t1000\ntian\t天\t1000\ntian\t田\t1000\n");
        let scores = |e: &Engine| -> Vec<(String, f64)> {
            e.set_context("今天");
            e.input("tian").into_iter().map(|c| (c.text, c.score)).collect()
        };
        let general = scores(&e);
        e.set_domain_lm(Some(Arc::new(Domain)));
        let once = scores(&e);
        assert_ne!(once, general, "混上领域模型要起作用");
        e.set_domain_lm(Some(Arc::new(Domain)));
        assert_eq!(scores(&e), once, "再设一次是换掉，不是再混一层");
        e.set_domain_lm(None);
        assert_eq!(scores(&e), general, "去掉以后回到通用模型");
    }

    #[test]
    fn context_merged_into_one_word_counts_as_common_pair() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("yao\t要\t1000000\nyao\t腰\t30000\n").unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(MergedPairLm));
        // 上文只有「我」和「今天我」（整段不是模型里的词）都要一样：取末尾模型认识的后缀
        for context in ["我", "今天我"] {
            e.set_context(context);
            let texts: Vec<String> = e.input("yao").into_iter().map(|c| c.text).collect();
            assert_eq!(texts.first().map(String::as_str), Some("要"), "{context}: {texts:?}");
        }
    }

    /// 只认字的模型：`pairs` 是见过的搭配，别的都给 `unseen`。
    struct TextOnlyLm {
        pairs: &'static [(&'static str, &'static str, f64)],
        words: &'static [&'static str],
        unseen: f64,
    }

    impl LanguageModel for TextOnlyLm {
        fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
            let Some(prev) = prev else { return 0.0 };
            let seen = self.pairs.iter().find(|p| p.0 == prev && p.1 == cur).map(|p| p.2);
            // 和 wordlm 一样：词表里没有的词扣分有下限
            let floor = if self.words.contains(&cur) { f64::MIN } else { wordlm::OOV_FLOOR };
            seen.unwrap_or(self.unseen.max(floor))
        }

        fn unseen_score(&self, _prev: &str) -> Option<f64> {
            Some(self.unseen)
        }

        fn knows_word(&self, word: &str) -> Option<bool> {
            Some(self.words.contains(&word))
        }
    }

    fn texts_after(e: &Engine, context: &str, raw: &str) -> Vec<String> {
        e.set_context(context);
        e.input_at(raw, 0).into_iter().map(|c| c.text).collect()
    }

    #[test]
    fn context_evidence_counts_for_the_usual_reading_only() {
        // 「我」后面常接「和」「会」，说的是 he、hui：打 huo、kuai 时不能靠这个排到前面
        let tsv = concat!(
            "he\t和\t6252031\nhe\t喝\t900000\n",
            "huo\t或\t8967870\nhuo\t活\t1317244\nhuo\t和\t4126\n",
            "hui\t会\t9000000\nhui\t回\t8000000\n",
            "kuai\t快\t2000000\nkuai\t块\t900000\nkuai\t会\t30000\n",
        );
        let lm = TextOnlyLm {
            pairs: &[("我", "和", 6.0), ("我", "会", 6.0)],
            words: &["我", "和", "喝", "或", "活", "会", "回", "快", "块"],
            unseen: -1.0,
        };
        let e = Engine::new(Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()), Arc::new(lm));
        assert_eq!(texts_after(&e, "我", "huo")[..3], ["或", "活", "和"]);
        assert_eq!(texts_after(&e, "我", "kuai")[..3], ["快", "块", "会"]);
        // 平时就这么读的，上文该起的作用一点不少
        assert_eq!(texts_after(&e, "我", "hui")[..2], ["会", "回"]);
        assert_eq!(texts_after(&e, "我", "he")[..2], ["和", "喝"]);
        assert_eq!(e.word_lm_context_score("我", "会", "hui"), 6.0);
        // 冷读音：比没见过的多出来的 7 分，只拿到那么一点
        let share = e.readings.share("会", "kuai");
        assert!(share < 0.01);
        let got = f64::from(e.word_lm_context_score("我", "会", "kuai"));
        assert!((got - (-1.0 + 7.0 * share)).abs() < 1e-5, "{got}");
    }

    #[test]
    fn rare_reading_needs_a_word_or_a_habit_to_come_first() {
        // 「还」太常用：接在有的词后面模型给的分高得离谱，打完折，打 huan 时照样压过「换」
        let tsv = concat!(
            "hai\t还\t6776145\nhuan\t换\t996459\nhuan\t还\t406569\nhuan\t欢\t300000\n",
            "gui\t归\t200000\ngui huan\t归还\t20000\n",
        );
        let make = || {
            let lm = TextOnlyLm {
                pairs: &[("页", "还", 90.0)],
                words: &["页", "归", "还", "换", "欢", "归还"],
                unseen: -1.0,
            };
            Engine::new(Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()), Arc::new(lm))
        };
        let e = make();
        assert!(e.word_lm_context_score("页", "还", "huan") > 4.0);
        // 平时就读 huan 的「换」排第一，「还」跟在后面
        assert_eq!(texts_after(&e, "页", "huan")[..2], ["换", "还"]);
        // 和前面的字拼得成词、词里就这么读：「归」后面的「还」
        assert_eq!(texts_after(&e, "归", "huan")[0], "还");
        // 这种读音自己常选
        for t in 0..8 {
            e.record_selection_with_pinyin_at("还", Some("huan"), t);
        }
        assert_eq!(texts_after(&e, "页", "huan")[0], "还");
        // 只在 hai 里常选不算
        let e = make();
        for t in 0..8 {
            e.record_selection_with_pinyin_at("还", Some("hai"), t);
        }
        assert_eq!(texts_after(&e, "页", "huan")[..2], ["换", "还"]);
    }

    #[test]
    fn rare_reading_stays_first_when_nothing_usual_is_as_common() {
        // 这个音节没有比它更常用、平时就这么读的字（qia 的「卡」）：排第一没错
        let e = engine("ka\t卡\t900000\nqia\t卡\t30000\nqia\t掐\t9000\n");
        assert!(e.readings.share("卡", "qia") < RARE_READING);
        assert_eq!(texts_after(&e, "信用", "qia")[..2], ["卡", "掐"]);
    }

    #[test]
    fn characters_the_model_never_saw_get_no_head_start() {
        // 「小伙子」后面很少接别的词，没见过的搭配都扣 4.2 分；「藨」连词表里都没有，以前按新词只扣 1.5，
        // 反倒比「表」「标」都靠前
        let tsv = "biao\t表\t3000000\nbiao\t标\t900000\nbiao\t藨\t250000\n";
        let lm = TextOnlyLm { pairs: &[], words: &["小伙子", "表", "标"], unseen: -4.2 };
        let e = Engine::new(Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()), Arc::new(lm));
        assert_eq!(texts_after(&e, "小伙子", "biao")[..3], ["表", "标", "藨"]);
        assert_eq!(e.word_lm_context_score("小伙子", "藨", "biao"), -4.2);
        // 词不一样：词表里没有的多半是新词，扣分照样有下限
        assert_eq!(e.word_lm_context_score("小伙子", "大模型", "da mo xing"), wordlm::OOV_FLOOR as f32);
    }

    #[test]
    fn neural_score_is_split_by_reading() {
        // 字级模型给的是整串字的概率：每个词再乘上这么读的可能
        let e = engine(concat!(
            "he\t和\t6000000\nhuo\t和\t6000\nhuo\t或\t9000000\nwo\t我\t9000000\n",
            "chu\t出\t900000\ncha\t差\t600000\nchai\t差\t6000\nchu chai\t出差\t90000\n",
        ));
        let cost = |before: &str, words: &[(&str, &str, usize, usize, bool)]| {
            e.reading_cost(before, &beam_path(words))
        };
        assert_eq!(cost("我", &[("或", "huo", 0, 0, true)]), 0.0);
        assert_eq!(cost("我", &[("和", "he", 0, 0, true), ("或", "huo", 0, 0, true)]), 0.0);
        let rare = cost("我", &[("和", "huo", 0, 0, true)]);
        assert!((rare - 0.001f64.ln()).abs() < 1e-3, "{rare}");
        // 整句中间的也算
        assert_eq!(cost("", &[("我", "wo", 0, 0, true), ("和", "huo", 0, 0, true)]), rare);
        // 和光标前的字拼得成词：照那个词里的读法
        assert_eq!(cost("出", &[("差", "chai", 0, 0, true)]), 0.0);
        // 只打了声母、词库不认识的段：看不出是哪种读音，不扣
        assert_eq!(cost("", &[("和", "h", 1, 0, true), ("xyz", "x y z", 3, 0, false)]), 0.0);
    }

    #[test]
    fn complete_syllable_keeps_its_own_characters_first() {
        // 「想」字频高得多，但 xian 已经打全了：本音节的字都排在补全出来的「想」前面；
        // 切成 xi'an 的整词「西安」分数差得不多，抬到第五个
        let mut tsv = String::from("xiang\t想\t50000000\nxi an\t西安\t400000\nxiao\t笑\t100\n");
        for (i, c) in "先现显线险仙咸鲜".chars().enumerate() {
            tsv.push_str(&format!("xian\t{c}\t{}\n", 1_000_000 - i * 100_000));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        let texts: Vec<String> = e.input("xian").into_iter().map(|c| c.text).collect();
        let at = |w: &str| texts.iter().position(|t| t == w);
        assert_eq!(texts.first().map(String::as_str), Some("先"), "{texts:?}");
        assert!(at("鲜") < at("想"), "补全的字排到了本音节的字前面：{texts:?}");
        assert_eq!(at("西安"), Some(4), "{texts:?}");
        // 没打全时照样出补全
        let texts: Vec<String> = e.input("xia").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "想"), "{texts:?}");
    }

    #[test]
    fn complete_syllable_chars_survive_crowded_completions() {
        // lia 只有「俩」（词频 99）：lian、liang、liao 补全出来的字比它常用得多，以前把束搜索
        // 这一段的名额全占了，「俩」排到第 60 个（#172）。打全的音节，本音节的字照样排在补全前面
        let mut tsv = String::from("lia\t俩\t99\nlia\t倆\t0.5\nli a\t理啊\t50\n");
        let chars: Vec<char> = ('\u{4E00}'..).take(60).collect();
        for (i, c) in chars.iter().enumerate() {
            let syllable = ["lian", "liang", "liao"][i % 3];
            tsv.push_str(&format!("{syllable}\t{c}\t{}\n", 100_000 - i * 1000));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let mut e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        e.set_max_candidates(300);
        let texts: Vec<String> = e.input("lia").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("俩"), "{texts:?}");
        // 补全出来的字接着排，生僻的异体字（倆）不提前，换切法凑的「理啊」也不提前
        assert_eq!(texts.get(1), Some(&chars[0].to_string()), "{texts:?}");
        let at = |w: &str| texts.iter().position(|t| t == w);
        assert!(at("倆").is_none_or(|i| i > 10), "{texts:?}");
        assert!(at("理啊").is_none_or(|i| i > 10), "{texts:?}");
        // 没打全的音节不受影响：lian 的字照样按词频
        let texts: Vec<String> = e.input("lian").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first(), Some(&chars[0].to_string()), "{texts:?}");
    }

    #[test]
    fn the_typed_reading_survives_hundreds_of_completions() {
        // renliziyua：yua 补成 yuan 能补出几百条整句（人力资源、人力 | 原……），束搜索终点只留前 160 条，
        // 照着打全了的（yu | a 的「人力滋育啊」）以前全被截掉，关掉补全才有。补全只能「加」候选
        let mut tsv = String::from("yu\t雨\t500\na\t啊\t500\n");
        for (i, c) in "人任认仁忍刃韧壬".chars().enumerate() {
            tsv.push_str(&format!("ren\t{c}\t{}\n", 900_000 - i * 1000));
        }
        for c in ('\u{4E00}'..).take(64) {
            tsv.push_str(&format!("yuan\t{c}\t100000\n"));
        }
        let lexicon: Arc<dyn Lexicon> = Arc::new(MemoryLexicon::from_tsv_str(&tsv).unwrap());
        let mut e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        e.set_max_candidates(1000);
        let texts: Vec<String> = e.input("renyua").into_iter().map(|c| c.text).collect();
        assert!(texts.iter().any(|t| t == "人雨啊"), "{texts:?}");
    }

    #[test]
    fn context_bigram_boosts_first_word() {
        let mut lm = BigramLm::new().with_backoff(0.001);
        lm.add_unigram("今天", 10.0);
        lm.add_unigram("天", 5.0);
        lm.add_unigram("田", 5.0);
        lm.add_bigram("今天", "天", 8.0);

        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("tian\t田\t200\ntian\t天\t100\n").unwrap());
        let e = Engine::new(lexicon, Arc::new(lm));

        let before = e.input_at("tian", 1);
        assert_eq!(before[0].text, "田", "没有上下文时按频次");

        e.set_context("今天");
        let after = e.input_at("tian", 1);
        assert_eq!(
            after[0].text,
            "天",
            "上下文应当把 天 提上来: {:?}",
            after.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        let tian = after.iter().find(|c| c.text == "天").unwrap();
        let tian_farm = after.iter().find(|c| c.text == "田").unwrap();
        assert!(tian.features.with_context == 1.0);
        assert!(
            tian.features.context_bigram_score > tian_farm.features.context_bigram_score,
            "{} vs {}",
            tian.features.context_bigram_score,
            tian_farm.features.context_bigram_score
        );
    }

    #[test]
    fn user_word_is_usable() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(e.add_user_word("wo wo te", "我特", 5000.0).is_ok());
        assert_eq!(e.user_words().len(), 1);
        let cands = e.input("wowote");
        assert!(
            cands.iter().any(|c| c.text == "我特"),
            "用户词应当能输入: {:?}",
            cands.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        assert!(e.remove_user_word("我特"));
        let after = e.input("wowote");
        assert!(!after.iter().any(|c| c.text == "我特"));
    }

    #[test]
    fn forget_word_clears_learning_and_saves_empty_dict() {
        let e = engine("ni hao\t你好\t10\n");
        e.add_user_word("wo wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        e.set_context("我特");
        e.record_selection("你好");
        assert_eq!(e.pair_count(), 1, "我特 -> 你好");
        assert!(e.forget_word("我特"));
        assert!(e.user_words().is_empty());
        assert_eq!(e.history_count("我特"), 0);
        assert_eq!(e.pair_count(), 0, "和它有关的搭配也去掉");
        assert!(!e.forget_word("我特"), "第二次没东西可忘");

        // 用户词全删光了也要存盘，不然旧的 user.tsv 留着，重启又回来
        let dir = std::env::temp_dir().join(format!("wowtype-forget-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("user.tsv");
        std::fs::write(&path, "wo wo te\t我特\t5000\n").unwrap();
        e.save_user_dict(&path).unwrap();
        let e2 = engine("ni hao\t你好\t10\n");
        assert_eq!(e2.load_user_dict(&path).unwrap(), 0);
        std::fs::remove_dir_all(&dir).ok();

        // 自定义词不忘
        e.lexicon().set_custom_tsv("ni hao\t妮好\n");
        e.record_selection("妮好");
        assert!(!e.forget_word("妮好"));
        assert_eq!(e.history_count("妮好"), 1);
    }

    /// can_forget 和 forget_word 说的一致：学过的才是 true，只看不改（右键菜单用，#229）。
    #[test]
    fn can_forget_matches_forget_word() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(!e.can_forget("你好"), "词库里本来就有、没学过");
        assert!(!e.can_forget(""));
        e.add_user_word("wo wo te", "我特", 5000.0).unwrap();
        assert!(e.can_forget("我特"), "用户词库里的");
        assert!(e.can_forget("我特"), "问一次不改什么");
        e.record_selection("你好");
        assert!(e.can_forget("你好"), "有选词热度");
        assert!(e.forget_word("我特") && e.forget_word("你好"));
        assert!(!e.can_forget("我特") && !e.can_forget("你好"));
        e.lexicon().set_custom_tsv("ni hao\t妮好\n");
        e.record_selection("妮好");
        assert!(!e.can_forget("妮好"), "自定义词不忘");
    }

    #[test]
    fn async_save_writes_in_background() {
        let e = engine("ni hao\t你好\t10\n");
        e.add_user_word("wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        let dir = std::env::temp_dir().join(format!("wowtype-async-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (dict, history) = (dir.join("user.tsv"), dir.join("history.tsv"));
        e.save_user_dict_async(&dict).unwrap();
        e.save_history_async(&history).unwrap();
        assert_eq!(e.save_wait(None), saver::SaveStatus::Done);
        let again = engine("ni hao\t你好\t10\n");
        assert_eq!(again.load_user_dict(&dict).unwrap(), 1);
        assert!(again.load_history(&history).unwrap() >= 1);
        assert_eq!(again.history_count("我特"), 1);

        // 后台排着旧的、接着同步存新的：同步的先等旧的写完，文件里是新的
        e.remove_user_word("我特");
        e.save_user_dict_async(&dict).unwrap();
        e.add_user_word("wo te", "沃特", 5000.0).unwrap();
        e.save_user_dict(&dict).unwrap();
        let text = std::fs::read_to_string(&dict).unwrap();
        assert!(text.contains("沃特") && !text.contains("我特"), "{text}");

        // 写不了的报一次错
        e.save_history_async(dir.join("没有这个目录/history.tsv")).unwrap();
        assert!(matches!(e.save_wait(None), saver::SaveStatus::Failed(_)));
        assert_eq!(e.save_wait(Some(std::time::Duration::ZERO)), saver::SaveStatus::Done);

        // 引擎释放时先写完
        e.save_history_async(&history).unwrap();
        drop(e);
        assert!(std::fs::read_to_string(&history).unwrap().contains("我特"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn invalid_user_pinyin_rejected() {
        let e = engine("ni hao\t你好\t10\n");
        assert!(e.add_user_word("zzz", "坏词", 1.0).is_err());
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn partial_tail_yields_completions() {
        let e = default_engine();
        let c = e.input("nih");
        assert!(
            c.iter().any(|x| x.text == "你好"),
            "nih 应当补全出 你好: {:?}",
            c.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()
        );
        let c = e.input("zhongg");
        assert!(
            c.iter().any(|x| x.text == "中国"),
            "zhongg 应当补全出 中国: {:?}",
            c.iter().map(|x| x.text.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn incomplete_last_syllable_prefers_real_word() {
        let e = default_engine();
        let c = e.input("niha");
        assert_eq!(c[0].text, "你好", "niha 应当优先给出 你好");
    }

    #[test]
    fn fuzzy_matches_zh_z() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("zhi dao\t知道\t5000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        // 纠错会把 zidao 当成漏按 h，这里只测模糊音开关；关着时的兜底另测
        e.set_typo_correction(false);
        e.set_fuzzy_fallback(false);
        assert!(
            !e.input("zidao").iter().any(|c| c.text == "知道"),
            "默认关闭模糊音时不应命中"
        );
        e.set_fuzzy(true);
        assert!(
            e.input("zidao").iter().any(|c| c.text == "知道"),
            "开启后 zi dao 应当匹配 zhi dao"
        );
    }

    #[test]
    fn fuzzy_matches_nasal() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("shang dian\t商店\t5000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_fuzzy(true);
        assert!(
            e.input("sangdian").iter().any(|c| c.text == "商店"),
            "sang dian 应当匹配 shang dian"
        );
    }

    #[test]
    fn typo_corrected_custom_word_is_not_promoted() {
        // #269：导入的自定义词里有词库本来就有的「及时」，打 nishi（n 和 j 相邻）不能把它顶到第一
        let e = engine(concat!(
            "ni shi\t你是\t300000\n",
            "ji shi\t及时\t900000\n",
            "ni\t你\t9000000\n",
            "shi\t是\t9000000\n",
        ));
        e.lexicon().set_custom_tsv("ji shi\t及时\n");
        let texts: Vec<String> = e.input("nishi").into_iter().map(|c| c.text).collect();
        assert_eq!(texts[0], "你是", "{texts:?}");
        // 照着打就是自定义词时照常排第一
        assert_eq!(e.input("jishi")[0].text, "及时");
    }

    /// 选得再多，也只说明这个字常用，说明不了这次是按错了键：`wol` 照着打读得通（我来、我俩），
    /// 常选的「我」不能把 l 当成多按的键吞掉、排到它们前面。
    #[test]
    fn picking_a_word_often_never_excuses_a_typo() {
        let tsv = concat!(
            "wo\t我\t29569261\nwo\t握\t50000\nwo lai\t我来\t312668\nwo lia\t我俩\t41383\nwo li\t窝里\t14502\n",
            "lai\t来\t3000000\nli\t里\t2000000\nlia\t俩\t40000\n",
            "zhong\t中\t7680869\nzhong\t种\t1500000\nzhong\t钟\t300000\nzhong bu\t中部\t114626\nzhong ban\t中班\t15410\n",
            "bu\t不\t20000000\nban\t办\t900000\n",
        );
        let corrected = |c: &Candidate| c.features.typo_count > 0.0;
        let before = engine(tsv);
        let e = engine(tsv);
        for _ in 0..60 {
            e.record_selection_with_pinyin("我", Some("wo"));
            e.record_selection_with_pinyin("中", Some("zhong"));
        }
        for raw in ["wol", "zhongb"] {
            assert!(!corrected(&before.input(raw)[0]), "{raw}：没学过时第一个是照着打的");
            let cands = e.input(raw);
            let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
            assert!(!corrected(&cands[0]), "{raw}：学过以后也是：{texts:?}");
        }
        // 学过的搭配也一样：刚上屏「中」，又常接着打「我」
        e.record_selection_with_pinyin("中", Some("zhong"));
        assert!(!corrected(&e.input("wol")[0]));

        // 照着字母读不通时，纠错的就是正经候选，照样按选得多少排
        let first = |e: &Engine| texts_after(e, "", "zhogn")[0].clone();
        assert_eq!(first(&before), "中");
        let e = engine(tsv);
        for _ in 0..5 {
            e.record_selection_with_pinyin("钟", Some("zhong"));
        }
        assert_eq!(first(&e), "钟");
        // 读得通时学来的加分也还在纠错候选之间管用，只是整体不往前
        let e = engine(tsv);
        for _ in 0..5 {
            e.record_selection_with_pinyin("握", Some("wo"));
        }
        let cands = e.input("wol");
        let of = |text: &str| cands.iter().position(|c| c.text == text && corrected(c));
        assert!(!corrected(&cands[0]));
        assert!(of("握") < of("我") || of("我").is_none(), "{:?} {:?}", of("握"), of("我"));
    }

    /// 同一个词既有照着打的（句首词，后面的字母留着接着打）、又有纠错出来的（多吞一个字母）时，留照着打的那条。
    #[test]
    fn a_typed_head_word_is_not_replaced_by_its_corrected_twin() {
        let e = engine(concat!(
            "te bie\t特别\t1065787\nte bie lei\t特别累\t9000000\n",
            "te\t特\t108981\nbie\t别\t900000\nlei\t累\t300000\ne\t鹅\t10\nli\t里\t10\n",
        ));
        let cands = e.input("tebieeli");
        assert_eq!((cands[0].text.as_str(), cands[0].features.typo_count), ("特别累", 1.0), "eli 当成 lei");
        let of = |text: &str| cands.iter().find(|c| c.text == text).map(|c| (c.features.typo_count, c.consumed));
        assert_eq!(of("特别"), Some((0.0, 5)), "后面的 eli 留着接着打");
    }

    /// 两个字母打反（xing 打成 xnig）纠出来的「新 | 模型」，字正好是简拼读出来的「新 | 模型 | 你给」（x 当 xing、
    /// g 当 gei）的开头：它没有换锚点的最后一个词，是把 nig 并进了前一个词，不让位，按分数比。
    /// 以前它挪到「新模型你给」后面，第一个成了分数更低的「辛模型」。
    #[test]
    fn a_correction_that_is_the_head_of_an_abbreviated_reading_keeps_its_place() {
        let e = engine(concat!(
            "xin\t新\t5000000\nxin\t辛\t200000\nmo xing\t模型\t500000\nmo xing\t魔性\t20000\n",
            "ni gei\t你给\t100000\nmo\t模\t100000\n",
        ));
        let cands = e.input("xinmoxnig");
        let first = (cands[0].text.as_str(), cands[0].features.typo_count);
        assert_eq!(first, ("新模型", 1.0), "{:?}", cands.iter().map(|c| &c.text).collect::<Vec<_>>());
    }

    /// 前面打全、后面只打首字母的整词（weiyj 的「违约金」）照样压着纠错出来的（j 当成按错的 i：「唯一」）。
    #[test]
    fn an_abbreviated_word_stays_ahead_of_a_correction() {
        let e = engine(concat!(
            "wei yue jin\t违约金\t50000\nwei yi\t唯一\t5000000\nwei\t为\t9000000\n",
            "yi\t一\t9000000\nyue\t约\t500000\njin\t金\t500000\n",
        ));
        let cands = e.input("weiyj");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        let at = |text: &str| texts.iter().position(|t| *t == text);
        assert_eq!(texts[0], "违约金", "{texts:?}");
        assert!(at("唯一").is_none_or(|i| i > 0), "{texts:?}");
    }

    /// 第一名是纠错出来的时，打全了的词也不排到补全出来的词后面。
    #[test]
    fn an_exact_word_stays_ahead_of_completions_behind_a_correction() {
        let mut e = engine(concat!(
            "ta\t他\t9000000000\nta\t她\t7870163\na\t阿\t10\n",
            "ta ai\t他爱\t27135\nta ai\t她爱\t18915\nta a\t她啊\t1111\n",
        ));
        // 词频高的补全、纠错把束搜索的名额占满（真词库里是 32 个），「她啊」只能从补长尾那一步进来
        e.config.beam.max_expansions_per_state = 2;
        let texts = texts_after(&e, "", "taa");
        let at = |text: &str| texts.iter().position(|t| t == text);
        assert_eq!(texts[0], "他", "{texts:?}");
        assert!(at("她啊") < at("她爱"), "{texts:?}");
    }

    #[test]
    fn custom_word_is_promoted_only_in_its_own_reading() {
        let e = engine(concat!(
            "tong xing\t通行\t200000\n",
            "tong xing\t同行\t90000\n",
            "tong hang\t同航\t90000\n",
            "tong hang\t同行\t100\n",
            "he\t和\t6252031\nhuo\t或\t8967870\nhuo\t和\t4126\n",
        ));
        assert_eq!(texts_after(&e, "", "tonghang")[0], "同航");
        e.lexicon().set_custom_tsv("tong hang\t同行\nhuo\t和\n");
        assert_eq!(texts_after(&e, "", "tonghang")[0], "同行");
        assert_eq!(texts_after(&e, "", "tongxing")[0], "通行", "加的是 tong hang");
        // 没打完、只打声母也认
        assert_eq!(texts_after(&e, "", "tongh")[0], "同行");
        // 自己加的冷僻读音照样排第一
        assert_eq!(texts_after(&e, "", "huo")[0], "和");
    }

    #[test]
    fn custom_word_matched_by_prefix_completion_is_not_promoted() {
        let e = engine(concat!(
            "zhong di\t种地\t25085\n",
            "zhong dian\t重点\t500988\n",
            "zhong dian\t重典\t900000\n",
        ));
        assert_eq!(e.input("zhongdi")[0].text, "种地");
        assert_eq!(e.input("zd")[0].text, "重典");

        e.lexicon().set_custom_tsv("zhong dian\t重点\t500988\n");
        assert_eq!(e.input("zhongdian")[0].text, "重点");
        let shorthand = e.input("zd");
        assert_eq!(shorthand[0].text, "重点");
        assert_eq!(shorthand[0].features.full_jianpin, 1.0);

        let candidates = e.input("zhongdi");
        assert!(candidates.iter().any(|c| {
            c.text == "重点" && c.features.typo_count == 0.0 && c.features.prefix_completion > 0.0
        }));
        assert_eq!(candidates[0].text, "种地");
    }

    #[test]
    fn reported_custom_word_typo_does_not_displace_exact_word() {
        let e = engine("sheng yu\t剩余\t100000\nsheng yi\t生意\t900000\n");
        e.lexicon().set_custom_tsv("sheng yi\t生意\n");
        let candidates = e.input("shengyu");
        assert_eq!(candidates[0].text, "剩余");
        assert!(candidates
            .iter()
            .skip(1)
            .any(|c| c.text == "生意" && c.features.typo_count > 0.0));
    }

    #[test]
    fn custom_codes_and_newlines() {
        let e = default_engine();
        e.lexicon().set_custom_tsv(
            "mail\tme@example.com\nwdyx\t我的邮箱\ndi zhi\t四川省\\n宜宾市\nbad1\t不收\n",
        );
        let c = e.input("mail");
        assert_eq!(c[0].text, "me@example.com");
        assert_eq!(c[0].consumed, 4);
        assert_eq!(e.input("wdyx")[0].text, "我的邮箱");
        assert_eq!(
            e.input("dizhi")[0].text,
            "四川省\n宜宾市",
            "\\n 换成真的换行"
        );
        assert!(
            !e.input("mai").iter().any(|c| c.text == "me@example.com"),
            "要整个编码对上"
        );
        assert_eq!(unescape_custom("a\\tb\\\\c\\x"), "a\tb\\c\\x");
    }

    #[test]
    fn duplicate_letter_typo() {
        // 音节中间同一个键多按一次（nihhao）也能纠成 ni hao
        let e = engine("ni hao\t你好\t10000\n");
        assert!(e.input("nihhao").iter().any(|c| c.text == "你好"));
    }

    #[test]
    fn fuzzy_groups_filter() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "nan ren\t男人\t5000\nfu jian\t福建\t5000\nzhi dao\t知道\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let has =
            |e: &Engine, input: &str, word: &str| e.input(input).iter().any(|c| c.text == word);
        // 默认只开平翘舌和前后鼻音
        assert!(has(&e, "zidao", "知道"));
        assert!(!has(&e, "lanren", "男人"), "n/l 默认不开");
        assert!(!has(&e, "hujian", "福建"), "f/h 默认不开");
        e.set_fuzzy_groups(crate::syllable::fuzzy::NL | crate::syllable::fuzzy::FH);
        assert!(has(&e, "lanren", "男人"));
        assert!(has(&e, "hujian", "福建"));
        assert!(!has(&e, "zidao", "知道"), "关掉平翘舌后 zi 不再等于 zhi");
        // n 和 r 都归到 l，但 n/r 本身不是一组
        e.set_fuzzy_groups(crate::syllable::fuzzy::ALL);
        assert!(!has(&e, "ranren", "男人"), "n 和 r 不该互相模糊");
        // 几个分组一起用：lan（n/l）+ leng（r/l、en/eng）
        assert!(has(&e, "lanleng", "男人"));
    }

    #[test]
    fn fuzzy_new_groups() {
        use crate::syllable::fuzzy;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "dong xi\t东西\t5000\nguang zhou\t广州\t5000\nxiang fa\t想法\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let has =
            |e: &Engine, input: &str, word: &str| e.input(input).iter().any(|c| c.text == word);
        // 默认：ian/iang、uan/uang 开，un/ong 不开
        assert!(has(&e, "guanzhou", "广州"));
        assert!(has(&e, "xianfa", "想法"));
        assert!(!has(&e, "dunxi", "东西"), "un/ong 默认不开");
        e.set_fuzzy_groups(fuzzy::UN);
        assert!(has(&e, "dunxi", "东西"));
        assert!(
            !has(&e, "guanzhou", "广州"),
            "关掉 uan/uang 后 guan 不再等于 guang"
        );
        // an/ang 和 ian/iang 分开：只开 an/ang 时 xian 不等于 xiang
        e.set_fuzzy_groups(fuzzy::AN);
        assert!(!has(&e, "xianfa", "想法"));
    }

    #[test]
    fn fuzzy_pair_groups() {
        use crate::syllable::fuzzy;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "huang se\t黄色\t5000\njun\t军\t5000\nzhong\t中\t5000\ndan\t单\t5000\nyun\t云\t5000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        e.set_fuzzy_fallback(false);
        let has =
            |e: &Engine, input: &str, word: &str| e.input(input).iter().any(|c| c.text == word);
        // 只开另外十二组时都对不上（yun 是 ün：yun = yong 算 un = iong，不算 un = ong）
        let new_groups = fuzzy::AN_AI | fuzzy::HUANG_WANG | fuzzy::UN_IONG | fuzzy::ENG_ONG;
        e.set_fuzzy_groups(fuzzy::ALL & !new_groups);
        let pairs = [("wangse", "黄色"), ("jiong", "军"), ("zheng", "中"), ("dai", "单"), ("yong", "云")];
        for (input, word) in pairs {
            assert!(!has(&e, input, word), "{input} 不该出 {word}");
        }
        e.set_fuzzy_groups(fuzzy::HUANG_WANG);
        assert!(has(&e, "wangse", "黄色"));
        e.set_fuzzy_groups(fuzzy::UN_IONG);
        assert!(has(&e, "jiong", "军"));
        assert!(has(&e, "yong", "云"), "yun 是 ün，和 yong 是 un = iong，不是 un = ong");
        e.set_fuzzy_groups(fuzzy::ENG_ONG);
        assert!(has(&e, "zheng", "中"));
        e.set_fuzzy_groups(fuzzy::AN_AI);
        assert!(has(&e, "dai", "单"));
        // 和换声母的分组叠着用：zeng 换声母 z -> zh、换韵母 eng -> ong
        e.set_fuzzy_groups(fuzzy::ENG_ONG);
        assert!(!has(&e, "zeng", "中"));
        e.set_fuzzy_groups(fuzzy::ENG_ONG | fuzzy::ZH);
        assert!(has(&e, "zeng", "中"));
        // 整个音节换完还能再换韵母：wan -> wang -> huang
        e.set_fuzzy_groups(fuzzy::HUANG_WANG | fuzzy::AN);
        assert!(has(&e, "wanse", "黄色"));
    }

    /// #93：精确读音本身有词时（zong 有「总」，dan si 有「单丝」），模糊音的词也要列出来、
    /// 按频次和精确读音的词排在一起。
    fn fuzzy_rank_engine() -> Engine {
        engine(concat!(
            "zong\t总\t3000\n",
            "zong\t宗\t800\n",
            "zhong\t中\t20000\n",
            "zhong\t钟\t5000\n",
            "si\t四\t3000\n",
            "si\t似\t2000\n",
            "shi\t是\t50000\n",
            "sou\t搜\t1000\n",
            "shou\t手\t8000\n",
            "dan\t单\t3000\n",
            "dan\t但\t5000\n",
            "dan si\t单丝\t5\n",
            "dan shi\t但是\t30000\n",
            "cu\t粗\t1000\n",
            "chu\t出\t8000\n",
            "lai\t来\t9000\n",
            "chu lai\t出来\t20000\n",
            "ji\t机\t5000\n",
            "sou ji\t搜集\t800\n",
            "shou ji\t手机\t20000\n",
        ))
    }

    fn position(e: &Engine, input: &str, word: &str) -> Option<usize> {
        e.input(input).iter().position(|c| c.text == word)
    }

    #[test]
    fn fuzzy_off_still_offers_common_word_when_exact_reading_is_junk() {
        // 模糊音关着：yingai 精确读音只能凑出「因 | 该」，按模糊音是「应该」，给出来排第一；
        // 精确读音本身有词时（dansi -> 单丝）不兜底
        let mut e = Engine::new(
            Arc::new(
                MemoryLexicon::from_tsv_str(concat!(
                    "yin\t因\t50000\n",
                    "gai\t该\t50000\n",
                    "ying gai\t应该\t5000000\n",
                    "dan si\t单丝\t5\n",
                    "dan shi\t但是\t3000000\n",
                ))
                .unwrap(),
            ),
            Arc::new(BigramLm::default()),
        );
        e.set_typo_correction(false);
        assert_eq!(position(&e, "yingai", "应该"), Some(0));
        assert_eq!(position(&e, "dansi", "但是"), None);
        e.set_fuzzy_fallback(false);
        assert_eq!(position(&e, "yingai", "应该"), None);
    }

    #[test]
    fn fuzzy_fallback_adds_a_common_word_after_the_typed_word() {
        // 模糊音关着：照着打的读法有够常用的整词（「半满」1170）时，按模糊音读的常用词「帮忙」排在它后面。
        // 只是加一个候选，比它分高就给，不用再高出 FUZZY_FALLBACK_LEAD
        let engine = |tsv: &str| {
            Engine::new(
                Arc::new(MemoryLexicon::from_tsv_str(tsv).unwrap()),
                Arc::new(BigramLm::default()),
            )
        };
        let mut e = engine(concat!(
            "ban\t半\t3000\n",
            "man\t满\t3000\n",
            "ban man\t半满\t1170\n",
            "bang mang\t帮忙\t574343\n",
        ));
        e.set_typo_correction(false);
        let texts: Vec<String> = e.input("banman").into_iter().map(|c| c.text).collect();
        assert_eq!(texts[..2], ["半满", "帮忙"], "{texts:?}");

        // 同一个词已经纠错出来、排在一串单字后面时，按模糊音的分挪到照着打的词后面（雾凇 zidao 的「知道」排第十）
        let e = engine(concat!(
            "zi\t自\t7000000\n",
            "zi\t子\t8000000\n",
            "zi\t字\t3000000\n",
            "zi\t资\t2000000\n",
            "zi\t紫\t900000\n",
            "zi\t姿\t800000\n",
            "zi\t滋\t700000\n",
            "dao\t到\t11000000\n",
            "zi dao\t自导\t5930\n",
            "zhi dao\t知道\t5567477\n",
        ));
        let texts: Vec<String> = e.input("zidao").into_iter().map(|c| c.text).collect();
        let at = texts.iter().position(|t| t == "知道");
        assert_eq!(at, texts.iter().position(|t| t == "自导").map(|i| i + 1), "{texts:?}");
    }

    #[test]
    fn fuzzy_competes_with_exact_reading() {
        let mut e = fuzzy_rank_engine();
        e.set_typo_correction(false);
        e.set_fuzzy_fallback(false);
        // 关掉模糊音（也不兜底）时照旧只有精确读音
        assert_eq!(position(&e, "zong", "中"), None);
        assert_eq!(position(&e, "si", "是"), None);
        assert_eq!(position(&e, "dansi", "但是"), None);
        assert_eq!(position(&e, "culai", "出来"), None);
        e.set_fuzzy(true);
        // 单音节：模糊音的字也列出来，常用的排在前面
        assert!(
            position(&e, "zong", "中").is_some_and(|p| p < 3),
            "zong 要有 中"
        );
        assert!(
            position(&e, "si", "是").is_some_and(|p| p < 3),
            "si 要有 是"
        );
        assert!(
            position(&e, "sou", "手").is_some_and(|p| p < 3),
            "sou 要有 手"
        );
        // 模糊读音的字常用到 e 倍（约 2.7 倍）以上才排到前面：中 20000 是总 3000 的 6.7 倍，在前；
        // 钟 5000 只有 1.7 倍，差不多常用，精确读音的「总」在前（以前扣 2.5，要常用 12 倍，「中」也在「总」后面）
        let zong: Vec<String> = e.input("zong").into_iter().take(3).map(|c| c.text).collect();
        assert_eq!(zong, ["中", "总", "钟"]);
        // 两个音节：常用词压过精确读音凑出来的冷门词
        assert_eq!(e.input("dansi")[0].text, "但是");
        assert_eq!(e.input("culai")[0].text, "出来");
        assert_eq!(e.input("souji")[0].text, "手机");
        // 精确读音的词还在
        assert!(position(&e, "dansi", "单丝").is_some());
        assert!(position(&e, "souji", "搜集").is_some());
    }

    #[test]
    fn fuzzy_competes_with_exact_reading_shuangpin() {
        use crate::shuangpin::Scheme;
        let mut e = fuzzy_rank_engine();
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Xiaohe);
        // 小鹤：zs = zong，sz = sou，si = si，culd = cu lai，djsi = dan si
        assert_eq!(position(&e, "zs", "中"), None);
        assert_eq!(position(&e, "djsi", "但是"), None);
        e.set_fuzzy(true);
        assert!(position(&e, "zs", "中").is_some_and(|p| p < 3));
        assert!(position(&e, "si", "是").is_some_and(|p| p < 3));
        assert!(position(&e, "sz", "手").is_some_and(|p| p < 3));
        assert_eq!(e.input("djsi")[0].text, "但是");
        assert_eq!(e.input("culd")[0].text, "出来");
        assert_eq!(e.input("szji")[0].text, "手机");
    }

    #[test]
    fn fuzzy_reading_of_a_much_more_common_word_goes_first() {
        // #429：开了 in=ing 打 bin，「兵」比「殡」常用得多，以前要常用 12 倍才排到前面（扣 2.5），到了第 25 个。
        // 现在常用 e 倍（约 2.7 倍）以上就在前面；差不多常用时照旧精确读音在前（宾 400 > 兵 500 / e）
        let mut e = engine("bin\t殡\t100\nbing\t兵\t500\nbin\t宾\t400\n");
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let c = e.input("bin");
        let texts: Vec<&str> = c.iter().map(|x| x.text.as_str()).collect();
        let at = |w: &str| texts.iter().position(|x| *x == w).unwrap();
        assert!(at("兵") < at("殡"), "{texts:?}");
        assert!(at("宾") < at("兵"), "{texts:?}");
    }

    #[test]
    fn fuzzy_penalty_counts_each_rule() {
        // 用的模糊音越多扣得越多：dan shi 一处，dang shi 两处
        let mut e = engine("dan shi\t但是\t1000\ndang shi\t当时\t1000\n");
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let c = e.input("dansi");
        let at = |w: &str| c.iter().position(|x| x.text == w);
        assert!(at("但是").unwrap() < at("当时").unwrap());
        // 同一个音节里声母、韵母各算一处：san -> shan 一处，san -> shang 两处
        let mut e = engine("dai san\t带伞\t1000\ndai shan\t带山\t1000\ndai shang\t带上\t1000\n");
        e.set_typo_correction(false);
        e.set_fuzzy(true);
        let c = e.input("daisan");
        let at = |w: &str| c.iter().position(|x| x.text == w);
        assert!(at("带伞").unwrap() < at("带山").unwrap());
        assert!(at("带山").unwrap() < at("带上").unwrap());
    }

    #[test]
    fn fuzzy_groups_between_pairs() {
        use crate::syllable::{fuzzy, fuzzy_groups_between, id_of};
        let g = |a: &str, b: &str| fuzzy_groups_between(id_of(a).unwrap(), id_of(b).unwrap());
        assert_eq!(g("zhang", "zan"), Some(fuzzy::ZH | fuzzy::AN));
        assert_eq!(g("niang", "lian"), Some(fuzzy::NL | fuzzy::IAN));
        assert_eq!(g("guang", "guan"), Some(fuzzy::UAN));
        assert_eq!(g("dong", "dun"), Some(fuzzy::UN));
        assert_eq!(g("chong", "cun"), Some(fuzzy::CH | fuzzy::UN));
        assert_eq!(g("jiong", "jun"), Some(fuzzy::UN_IONG));
        assert_eq!(g("yong", "yun"), Some(fuzzy::UN_IONG), "yong 按 iong 算");
        assert_eq!(g("zheng", "zhong"), Some(fuzzy::ENG_ONG));
        assert_eq!(g("keng", "kong"), Some(fuzzy::ENG_ONG));
        assert_eq!(g("zeng", "zhong"), Some(fuzzy::ZH | fuzzy::ENG_ONG));
        assert_eq!(g("dai", "dan"), Some(fuzzy::AN_AI));
        assert_eq!(g("huang", "wang"), Some(fuzzy::HUANG_WANG));
        assert_eq!(g("wan", "huang"), Some(fuzzy::HUANG_WANG | fuzzy::AN));
        assert_eq!(g("wang", "huan"), Some(fuzzy::HUANG_WANG | fuzzy::UAN));
        // 韵母只能换一步：要换两步的不算
        assert_eq!(g("dai", "dang"), None);
        assert_eq!(g("zhen", "zhong"), None);
        assert_eq!(g("dun", "deng"), None);
        assert_eq!(g("wan", "huan"), None);
        assert_eq!(g("huang", "fang"), None, "uang 和 ang 不是一组");
        assert_eq!(g("ren", "leng"), Some(fuzzy::RL | fuzzy::EN));
        assert_eq!(g("nu", "ru"), None);
        assert_eq!(g("ying", "yin"), Some(fuzzy::IN));
        assert_eq!(g("shi", "shi"), Some(0));
    }

    #[test]
    fn shuangpin_input() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str("zhong guo\t中国\t8000\nni hao\t你好\t10000\n").unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        assert!(
            !e.input("vsgo").iter().any(|c| c.text == "中国"),
            "默认全拼模式下 vsgo 不应命中"
        );
        e.set_shuangpin(true);
        assert!(
            e.input("vsgo").iter().any(|c| c.text == "中国"),
            "双拼 vsgo 应当命中 中国"
        );
        assert!(
            e.input("nihk").iter().any(|c| c.text == "你好"),
            "双拼 nihk 应当命中 你好"
        );
    }

    fn shuangpin_abbrev_engine(scheme: crate::shuangpin::Scheme) -> Engine {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(concat!(
                "shen me\t什么\t90000\n",
                "zhe ge\t这个\t80000\n",
                "zhong guo\t中国\t70000\n",
                "shi chang\t市场\t60000\n",
                "zeng\t增\t20000\n",
                "zeng\t曾\t10000\n",
                "zeng\t赠\t3000\n",
                "shi\t是\t100000\n",
                "shi\t时\t50000\n",
                "shi\t事\t40000\n",
                "shi\t实\t30000\n",
                "shi\t十\t20000\n",
                "shi\t使\t10000\n",
                "shi\t世\t9000\n",
            ))
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_max_candidates(100);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(scheme);
        e
    }

    #[test]
    fn shuangpin_abbrev_initials_only() {
        // #268：双拼里只打声母（简拼）。s m 在自然码、小鹤里都读不通（sian），整个当简拼
        use crate::shuangpin::Scheme;
        for scheme in [Scheme::Ziranma, Scheme::Xiaohe] {
            let mut e = shuangpin_abbrev_engine(scheme);
            let c = e.input("sm");
            assert_eq!(c[0].text, "什么", "{scheme:?} sm：{c:?}");
            assert_eq!(c[0].consumed, 2);
            // sh 也能用方案里的声母键 u 打
            assert_eq!(e.input("um")[0].text, "什么", "{scheme:?} um");
            assert_eq!(e.shuangpin_display("sm").as_deref(), Some("s'm"));
            // zg 两个方案里都是 zeng：双拼读出来的字排在前面，简拼的「中国」「这个」只往后加
            let c = e.input("zg");
            let at = |t: &str| c.iter().position(|x| x.text == t);
            assert_eq!(c[0].text, "增", "{scheme:?} zg：{c:?}");
            let guo = at("中国").unwrap_or_else(|| panic!("{scheme:?} zg 没有中国：{c:?}"));
            assert!(at("这个").is_some(), "{scheme:?} zg：{c:?}");
            for zeng in ["增", "曾", "赠"] {
                assert!(at(zeng).unwrap() < guo, "{scheme:?} zg：{zeng} 该在中国前面：{c:?}");
            }
            assert!(c.iter().all(|x| x.consumed == 2 || is_raw_candidate(x)), "{c:?}");
            // 加进来的带简拼的标记（和全拼的简拼一样，不变量检查、选过的提前都认它）
            assert!(c[guo].features.full_jianpin > 0.0, "{c:?}");
            // 关掉以后只有双拼的读法
            e.set_shuangpin_abbrev(false);
            assert!(!e.input("sm").iter().any(|x| x.text == "什么"));
            assert!(!e.input("zg").iter().any(|x| x.text == "中国"));
            assert_eq!(e.shuangpin_display("sm").as_deref(), Some("sm"));
        }
    }

    #[test]
    fn shuangpin_abbrev_keeps_the_typed_syllable_first() {
        // 小鹤 ui = shi，也是简拼 sh ch（市场）：shi 的前五个字一个不让，市场接在后面
        let e = shuangpin_abbrev_engine(crate::shuangpin::Scheme::Xiaohe);
        let c = e.input("ui");
        let texts: Vec<&str> = c.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(&texts[..5], &["是", "时", "事", "实", "十"], "{texts:?}");
        let market = texts.iter().position(|t| *t == "市场").expect("ui 有市场");
        assert!(market >= 5, "{texts:?}");
        for ch in ["使", "世"] {
            assert!(texts.contains(&ch), "shi 的字一个都不能少：{texts:?}");
        }
        // 自然码 vg = zheng，词库里没有 zheng 的字：简拼的整个排在前面（v = zh）
        let e = shuangpin_abbrev_engine(crate::shuangpin::Scheme::Ziranma);
        let c = e.input("vg");
        assert_eq!(c[0].text, "这个", "{c:?}");
        assert!(c.iter().take(2).any(|x| x.text == "中国"), "{c:?}");
        // zh 键只当 zh：不会拆成 z、h 两个音节
        assert!(c.iter().all(|x| x.pinyin.split_whitespace().count() <= 2), "{c:?}");
    }

    #[test]
    fn shuangpin_xiaohe_ng_keeps_both_readings() {
        use crate::shuangpin::Scheme;
        let mut e = engine("neng\t能\t90000\nneng\t螚\t5000\nng\t嗯\t20000\n");
        e.set_shuangpin(true);
        for scheme in [Scheme::Xiaohe, Scheme::Ziranma] {
            e.set_shuangpin_scheme(scheme);
            let candidates = e.input("ng");
            let neng: Vec<_> = candidates
                .iter()
                .filter(|c| c.pinyin == "neng")
                .map(|c| (c.text.as_str(), c.consumed))
                .collect();
            assert_eq!(neng, [("能", 2), ("螚", 2)], "{scheme:?}");
            let ng = candidates
                .iter()
                .find(|c| c.text == "嗯")
                .map(|c| (c.pinyin.as_str(), c.consumed));
            assert_eq!(ng, (scheme == Scheme::Xiaohe).then_some(("ng", 2)));
        }
    }

    #[test]
    fn shuangpin_colliding_readings_rank_together() {
        use crate::shuangpin::Scheme;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "luo ji\t逻辑\t100000\nlian luo\t联络\t100000\n\
                 luo\t洛\t20000\nluo\t络\t30000\nlo\t咯\t5000\n\
                 ji\t机\t80000\njiu\t就\t90000\n\
                 lian\t连\t80000\nlian\t练\t60000\nlian\t脸\t50000\nlong\t龙\t70000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Ziranma);
        let texts = |input: &str| -> Vec<String> {
            e.input(input).into_iter().map(|c| c.text).collect()
        };
        // lo 和 luo 撞码：两个读法的候选要按分数一起排，luo 读法打全的「逻辑」不能被
        // lo 读法的长尾压在后面（#226）
        let loji = texts("loji");
        assert_eq!(loji.first().map(String::as_str), Some("逻辑"), "{loji:?}");
        // 配成对的 ji 已经打全，不能再补成 jiu：两个读法都会补出「咯就」「络就」这类硬凑词
        assert!(!loji.iter().any(|t| t.contains('就')), "{loji:?}");
        // lian 和 lo/luo 同理，不能让单字长尾把「联络」挤出候选
        let lmlo = texts("lmlo");
        assert_eq!(lmlo.first().map(String::as_str), Some("联络"), "{lmlo:?}");
    }

    fn shuangpin_collision_engine() -> Engine {
        use crate::shuangpin::Scheme;
        let mut e = engine(concat!(
            "luo ji\t逻辑\t100000\n",
            "luo ji\t落籍\t10\n",
            "luo\t落\t40000\n",
            "luo\t罗\t30000\n",
            "luo\t络\t20000\n",
            "lo\t咯\t5000\n",
            "ji\t机\t80000\n",
            "ji\t几\t60000\n",
        ));
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(Scheme::Ziranma);
        e.set_max_candidates(300);
        e
    }

    #[test]
    fn shuangpin_collision_keeps_learned_word_first() {
        // 两种读法合并以后照样走「选过的提前」：不能再按分数重排，把选过的冷门词又压回去
        let e = shuangpin_collision_engine();
        let t0 = 1_000_000;
        assert_eq!(e.input_at("loji", t0)[0].text, "逻辑");
        e.record_selection_at("落籍", t0 + 1);
        e.record_selection_at("落籍", t0 + 2);
        let texts: Vec<String> = e.input_at("loji", t0 + 10).into_iter().map(|c| c.text).collect();
        assert_eq!(texts[0], "落籍", "{texts:?}");
        // 冷门读法（lo）的单字选过也一样，至少排到第二
        let before: Vec<String> = e.input_at("lo", t0 + 3).into_iter().map(|c| c.text).collect();
        assert!(before.iter().position(|t| t == "咯") > Some(1), "{before:?}");
        e.record_selection_at("咯", t0 + 3);
        e.record_selection_at("咯", t0 + 4);
        let texts: Vec<String> = e.input_at("lo", t0 + 10).into_iter().map(|c| c.text).collect();
        assert!(texts[..2].iter().any(|t| t == "咯"), "{texts:?}");
    }

    #[test]
    fn shuangpin_collision_keeps_more_candidates_tail() {
        // 合并发生在排位置之前：翻页长尾（第一个音节的单字）不被截掉，也不按分数插到整词中间
        let e = shuangpin_collision_engine();
        let cands = e.input("loji");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts[0], "逻辑", "{texts:?}");
        let heads: Vec<usize> = (0..cands.len()).filter(|&i| cands[i].consumed < 4).collect();
        for ch in ["落", "罗", "络"] {
            let at = texts.iter().position(|t| *t == ch);
            assert!(at.is_some_and(|i| cands[i].consumed == 2), "{ch}: {texts:?}");
        }
        // 句首的单字都排在用完整个输入的候选后面
        let first_head = heads[0];
        assert!(
            cands[first_head..].iter().all(|c| c.consumed < 4),
            "{texts:?}"
        );
    }

    #[test]
    fn shuangpin_prefix_and_trailing_key() {
        use crate::shuangpin::Scheme;
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "zhong guo\t中国\t8000\nren\t人\t9000\nzhong guo ren\t中国人\t3000\n\
                 ni hao\t你好\t10000\nni\t你\t9000\nhao\t好\t9000\nzhong\t中\t9000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);
        // 自然码 vs go rf：句首词「中」用掉前 2 个键
        let c = e.input("vsgorf");
        assert!(
            c.iter().any(|x| x.text == "中国人" && x.consumed == 6),
            "{c:?}"
        );
        assert!(c.iter().any(|x| x.text == "中" && x.consumed == 2), "{c:?}");
        // 句首词「你好」用掉前 4 个键（隔音符也算进去）
        let c = e.input("ni'hkvs");
        assert!(
            c.iter().any(|x| x.text == "你好" && x.consumed == 5),
            "{c:?}"
        );
        // 最后单一个键当声母
        assert!(e.input("vsg").iter().any(|x| x.text == "中国"));
        assert_eq!(e.shuangpin_display("vsgo").as_deref(), Some("zhong'guo"));
        // 换成小鹤：hao 是 hc
        e.set_shuangpin_scheme(Scheme::Xiaohe);
        assert!(e.input("nihc").iter().any(|x| x.text == "你好"));
        // 学习时传进来的拼音是全拼
        assert!(e.input("nihk").iter().all(|x| x.text != "你好"));
    }

    #[test]
    fn shuangpin_preserves_decoded_syllables() {
        use crate::shuangpin::{encode, SCHEMES};
        let mut e = engine(concat!(
            "xi an\t西安\t900000\n",
            "xian\t先\t30000\n",
            "li a\t里阿\t900000\n",
            "lia\t俩\t30000\n",
            "che chuang ce\t车窗测\t30000\n",
            "che chu ang ce\t撤出昂测\t900000\n",
        ));
        e.set_shuangpin(true);
        for scheme in SCHEMES {
            e.set_shuangpin_scheme(scheme);
            let keys = |pinyin: &str| -> String {
                pinyin
                    .split_whitespace()
                    .flat_map(|s| encode(scheme, s)[0])
                    .map(char::from)
                    .collect()
            };
            for (reading, expected, rejected) in [
                ("xi an", "西安", "先"),
                ("xian", "先", "西安"),
                ("li a", "里阿", "俩"),
                ("lia", "俩", "里阿"),
                ("che chuang ce", "车窗测", "撤出昂测"),
            ] {
                let input = keys(reading);
                let candidates = e.input(&input);
                assert!(
                    candidates.iter().any(|c| c.text == expected && c.consumed == input.len()),
                    "{scheme:?} {input}: {candidates:?}"
                );
                assert!(
                    candidates.iter().all(|c| c.text != rejected),
                    "{scheme:?} {input}: {candidates:?}"
                );
            }
        }
    }

    #[test]
    fn shuangpin_completed_syllable_does_not_expand() {
        // 来自 #265（Kxuan）：pre-release 上已经由别的改动修好，留着测试防回退
        // 双拼每个音节固定两个键：打满的音节就是完整的，不能再当「没打完」去补全。
        // whlo（自然码）= wang'luo，l+o 同时是 luo 和 lo；以前第一个变体 wang'lo 又把
        // lou、long 当补全放到了最前面（望楼、王龙），wang'luo 的词反而排到后面。
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(concat!(
                "wang luo\t网络\t9000\n",
                "wang luo\t网罗\t8000\n",
                "wang lou\t望楼\t7000\n",
                "wang long\t王龙\t6000\n",
                "wang lo\t望咯\t5000\n",
                "shuan guo\t涮锅\t4000\n",
                "zhong guo\t中国\t8000\n",
            ))
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.set_shuangpin(true);

        let c = e.input("whlo");
        assert_eq!(c[0].text, "网络", "{c:?}");
        assert!(
            c.iter().all(|x| x.pinyin != "wang lou" && x.pinyin != "wang long"),
            "打满的音节不该补全出 lou/long：{c:?}"
        );
        // 重码的另一种读法（wang'lo 语气词）仍然查得到
        assert!(c.iter().any(|x| x.pinyin == "wang lo"), "{c:?}");

        // ud = shuang：不该补全成 shuan'guo（涮锅）
        assert!(
            e.input("ud").iter().all(|x| x.pinyin != "shuan guo"),
            "ud 不该补全出 shuan guo"
        );

        // 最后单一个键仍是没打完的声母：补全照常（vsg = zhong'g -> 中国）
        assert!(e.input("vsg").iter().any(|x| x.text == "中国"));
    }

    #[test]
    fn english_input_yields_raw_candidate() {
        let e = default_engine();
        let c = e.input("hello");
        assert_eq!(c.first().map(|x| x.text.as_str()), Some("hello"));
        assert!(c.iter().any(|x| x.text == "hello"));

        // 原始大小写要保留
        let c = e.input("Hello");
        assert_eq!(c[0].text, "Hello");

        // 只有未登录兜底时，原始串排最前
        let c = e.input("ok");
        assert_eq!(
            c[0].text,
            "ok",
            "{:?}",
            c.iter().map(|x| &x.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn known_english_word_beats_typo_corrected_chinese() {
        let e = engine(concat!(
            "he\t和\t9000\n",
            "lo\t咯\t500\n",
            "she\t设\t5000\n",
            "shen\t神\t9000\n",
            "ni hao\t你好\t100000\n",
        ));
        assert_eq!(
            e.load_english_str("hello\thello\nshe\tshe\nGitHub\tGitHub\nJanuary\tJan\n"),
            3
        );
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };

        // 中文只能靠纠错凑出来时，已知英文词排第一
        assert_eq!(texts("hello")[0], "hello");
        // 全小写输入用词表里的写法，自己打了大写就照原样
        assert_eq!(texts("github")[0], "GitHub");
        assert_eq!(texts("Github")[0], "Github");
        // 本身就是完整拼音的英文词，中文在前，英文排第 6（候选不足时排最后）
        let she = texts("she");
        let pos = she.iter().position(|t| t == "she").expect("应当有 she");
        assert!(pos == 5 || (pos >= 1 && pos == she.len() - 1), "{she:?}");
        // 缩写编码（Jan -> January）不当作英文词
        assert!(!texts("jan").iter().any(|t| t == "January"));
    }

    #[test]
    fn explicit_uppercase_unknown_word_comes_first() {
        // Verah 不是词表里的词：ve'ra'h 只能靠两处纠错凑成「个大和」。打了大写就是想要原样上屏
        let e = engine("ge\t个\t1000\nda\t大\t1000\nhe\t和\t1000\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(texts("Verah")[0], "Verah", "{:?}", texts("Verah"));
        // 没打大写时按原来的规则（纠了两处错的中文排第一）
        assert_eq!(texts("verah")[0], "个大和", "{:?}", texts("verah"));
        // 完整的拼音词不受影响（Nihao 还是要「你好」）
        let pinyin = engine("ni hao\t你好\t100000\n");
        let pinyin_texts =
            |input: &str| -> Vec<String> { pinyin.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(
            pinyin_texts("Nihao")[0],
            "你好",
            "{:?}",
            pinyin_texts("Nihao")
        );
    }

    /// 一直按着 Shift 打的缩写、词表里大小写混写的英文词：原样排第一，能读成拼音也一样。
    #[test]
    fn deliberate_uppercase_comes_first_even_if_it_reads_as_pinyin() {
        let e = engine(concat!(
            "ai\t爱\t900000\na\t啊\t500000\npi\t屁\t1000\nren\t人\t900000\nhao\t好\t900000\n",
            "ta\t他\t900000\nni\t你\t900000\nni hao\t你好\t900000\nhu ran\t忽然\t300000\n",
            "wo\t我\t900000\nyong\t用\t900000\nwo yong\t我用\t900000\n",
            "ou\t欧\t1000\npen\t喷\t1000\no\t哦\t1000\n",
        ));
        assert_eq!(e.load_english_str("ai\tAI\nopenai\tOpenAI\n"), 2);
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        // 词表里有的、没有的、只打了一个字母的
        for raw in ["AI", "API", "HR", "T", "OpenAI"] {
            let got = texts(raw);
            assert_eq!(got[0], raw, "{got:?}");
            assert_eq!(got.iter().filter(|t| *t == raw).count(), 1, "{got:?}");
            assert!(got.len() > 1, "中文候选还在，排在后面：{got:?}");
        }
        // 学过也一样：平时用 ai 选「爱」，打 AI 还是要 AI
        for _ in 0..20 {
            e.record_selection_with_pinyin("爱", Some("ai"));
        }
        assert_eq!(texts("AI")[0], "AI");
        assert_eq!(texts("ai")[0], "爱");
        // 只有开头大写、一句话里夹着大写：照旧出中文
        assert_eq!(texts("Nihao")[0], "你好");
        assert_eq!(texts("NIhao")[0], "你好");
        assert_eq!(texts("Ai")[0], "爱");
        assert_eq!(texts("woyongAI")[0], "我用爱");
    }

    #[test]
    fn selected_english_original_is_learned_after_threshold() {
        let e = engine("ge\t个\t1000\nda\t大\t1000\nhe\t和\t1000\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        for _ in 0..2 {
            e.record_english_selection_at("Verah", 1_000_000);
        }
        assert_eq!(e.learned_english("verah"), None, "没选够次数先不收");
        assert_eq!(texts("verah")[0], "个大和");

        e.record_english_selection_at("Verah", 1_000_000);
        assert_eq!(e.learned_english("verah").as_deref(), Some("Verah"));
        // 小写输入还原成学到的写法并排第一，纠错凑出来的中文不再出现
        assert_eq!(texts("verah"), ["Verah"], "{:?}", texts("verah"));
        assert_eq!(texts("Verah")[0], "Verah");

        // 右键菜单据此给「忘掉这个词」：选过的英文原串能忘，没选过的不给
        assert!(e.can_forget("Verah") && !e.can_forget("Zoey"));
        // 忘掉以后回到没学过的样子
        assert!(e.forget_word("Verah"));
        assert!(!e.can_forget("Verah"));
        assert_eq!(e.learned_english("verah"), None);
        assert_eq!(texts("verah")[0], "个大和");
    }

    #[test]
    fn english_merge_keeps_the_newer_selection() {
        // Windows 上每个应用进程各有一个引擎，存盘前会把别的进程的 history.tsv 读进来合并
        let dir = std::env::temp_dir().join(format!("wowtype-english-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        let now = now_ms();

        // 文件里的更晚、收下了：合并进来
        let old = engine("ge\t个\t1000\n");
        old.record_english_selection_at("Verah", now - 120_000);
        let newer = engine("ge\t个\t1000\n");
        for _ in 0..3 {
            newer.record_english_selection_at("Verah", now);
        }
        newer.save_history(&path).unwrap();
        old.load_history(&path).unwrap();
        assert_eq!(old.learned_english("verah").as_deref(), Some("Verah"));
        std::fs::remove_file(&path).unwrap();

        // 内存里的更晚（还没选够）：不被文件里旧的收下状态盖回去
        let stale = engine("ge\t个\t1000\n");
        for _ in 0..3 {
            stale.record_english_selection_at("Verah", now - 120_000);
        }
        stale.save_history(&path).unwrap();
        let fresh = engine("ge\t个\t1000\n");
        fresh.record_english_selection_at("Verah", now);
        fresh.load_history(&path).unwrap();
        assert_eq!(fresh.learned_english("verah"), None, "内存里更晚的算数");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn enter_style_raw_letters_are_not_learned() {
        // 没有从候选框里选（回车上屏）时不经 record_english_selection：
        // 这里验证引擎只认显式调用，原始串长度/字符不合适也不收
        let e = default_engine();
        assert_eq!(e.record_english_selection_at("a", 1), 0.0);
        assert_eq!(e.record_english_selection_at("密码1", 1), 0.0);
        assert_eq!(e.record_english_selection_at("hunter2", 1), 0.0);
        assert_eq!(e.learned_english("hunter2"), None);
    }

    #[test]
    fn english_word_beats_chinese_sentence_made_of_abbreviations() {
        // ok -> 哦 | 可（o + k）是两个词硬凑的；bug -> 不过（bu + g）是一个词还没打完
        let e = engine("o\t哦\t900000\nke\t可\t900000\nbu guo\t不过\t500000\nbu\t不\t1000000\n");
        e.load_english_str("ok\nbug\n");
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        assert_eq!(texts("ok").first().map(String::as_str), Some("ok"), "{:?}", texts("ok"));
        let bug = texts("bug");
        assert_eq!(bug.first().map(String::as_str), Some("不过"), "{bug:?}");
        assert_eq!(bug.get(1).map(String::as_str), Some("bug"), "{bug:?}");
    }

    /// 词表里的英文词小写打出来排第几，看中文是怎么来的（[`english_position`]）。
    #[test]
    fn known_english_word_position_depends_on_where_the_chinese_comes_from() {
        let e = engine(concat!(
            "hu\t呼\t90000\nman\t满\t90000\ndang\t当\t900000\ner\t二\t900000\ndan ger\t单个儿\t100\n",
            "chang e\t嫦娥\t90000\nchang\t长\t900000\ne\t饿\t90000\n",
            "chan\t产\t90000\nce\t测\t90000\nchang che\t敞车\t9000000\n",
            "po da fang\t破大防\t90000\nbu yao\t不要\t900000\nbu guo\t不过\t900000\nbu\t不\t900000\n",
        ));
        let words = ["human", "danger", "change", "chance", "pdf", "by", "bug"];
        assert_eq!(e.load_english_str(&words.join("\n")), words.len());
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        let top = |input: &str| -> Vec<String> { texts(input).into_iter().take(2).collect() };
        // 没有这个读音的词，中文是几个字硬凑的、靠模糊音猜的：英文第一，中文跟在后面
        assert_eq!(top("human"), ["human", "呼满"]);
        assert_eq!(top("chance"), ["chance", "敞车"]);
        // 词库里有照着打全的词、简拼的词：前 5 个留给中文（这里的词库小，凑不满 5 个）。
        // 词很冷僻、排第一的是硬凑的也一样
        for (input, first, word) in [
            ("change", "嫦娥", "嫦娥"),
            ("danger", "当二", "单个儿"),
            ("by", "不要", "不要"),
            ("pdf", "破大防", "破大防"),
        ] {
            let got = texts(input);
            let at = |text: &str| got.iter().position(|t| t == text).expect(text);
            assert_eq!(got[0], first, "{got:?}");
            assert!(at(word) < at(input) && at(input) <= 5, "{got:?}");
        }
        // 一个词还没打完：英文第二
        assert_eq!(top("bug"), ["不过", "bug"]);
        // 选够次数收下了：简拼的也排第一，照着打全的词照旧排在前面
        for word in ["pdf", "change"] {
            (0..3).for_each(|_| _ = e.record_english_selection_at(word, 1_000_000));
        }
        assert_eq!(top("pdf"), ["pdf", "破大防"]);
        assert_eq!(texts("change")[0], "嫦娥");
    }

    /// 双拼每两键一个音节，几个词拼的短语也是照着打全的，多半就是要它：英文排第二，不排第一。
    #[test]
    fn known_english_word_follows_a_typed_out_double_pinyin_phrase() {
        let lexicon = "bu neng\t不能\t900000\nle\t了\t9000000\nbu\t不\t900000\nneng\t能\t900000\n";
        let e = engine(lexicon).with_config(EngineConfig {
            shuangpin: true,
            shuangpin_scheme: crate::shuangpin::Scheme::Xiaohe,
            ..EngineConfig::default()
        });
        e.load_english_str("bungle\n");
        let got: Vec<String> = e.input("bungle").into_iter().take(2).map(|c| c.text).collect();
        assert_eq!(got, ["不能了", "bungle"]);
        // 全拼里同样的字母只能硬凑（bun g le），英文第一
        let e = engine(lexicon);
        e.load_english_str("bungle\n");
        assert_eq!(e.input("bungle")[0].text, "bungle");
    }

    #[test]
    fn junk_sentence_does_not_follow_a_clear_word() {
        // 你好比「泥 | 好」高得多：硬凑的整句不占第二位；英文词后面不出两处纠错硬解的中文
        let e = engine("ni hao\t你好\t1000000\nni\t泥\t10000\nhao\t好\t100000\n");
        let texts: Vec<String> = e.input("nihao").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("你好"), "{texts:?}");
        assert!(!texts.iter().any(|t| t == "泥好"), "{texts:?}");
    }

    #[test]
    fn swapped_keys_beat_a_wrong_key() {
        // meiyuo：两键按反是「没有」，按错一个键（y 当 g）是「美国」；美国词频高一些，
        // 但打反比按错常见，没有排第一
        let e = engine("mei you\t没有\t500000\nmei guo\t美国\t900000\n");
        let texts: Vec<String> = e.input("meiyuo").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("没有"), "{texts:?}");
    }

    #[test]
    fn swapped_keys_across_a_word_boundary() {
        // tianqyiinggai：qi 和 ying 交界上的 i、y 按反了。跨音节按反以前只能整个装进一个词里（弃婴），
        // 「天气 | 应该」要在两个音节中间断词，拼不出来，第一个是「天弃婴该」
        let e = engine(concat!(
            "tian qi\t天气\t500000\n",
            "ying gai\t应该\t800000\n",
            "qi ying\t弃婴\t3000\n",
            "tian\t天\t300000\n",
            "qi\t气\t100000\n",
            "ying\t应\t100000\n",
            "gai\t该\t100000\n",
        ));
        let input = "tianqyiinggai";
        let all = e.input(input);
        let texts: Vec<&str> = all.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts.first().copied(), Some("天气应该"), "{texts:?}");
        // 交界不在字母上：「天气」不能当句首词（选了会吞掉 tianqy，剩下的 iinggai 读不通）
        assert!(all.iter().all(|c| c.text != "天气" || c.consumed == input.len()), "{texts:?}");
        // 打对了的照旧
        assert_eq!(e.input("tianqiyinggai")[0].text, "天气应该");
        // 两个音节在一个词里的照旧整个用一条边（nhiao -> 你好）
        let e = engine("ni hao\t你好\t500000\nni\t你\t100000\nhao\t好\t100000\nniao\t鸟\t50000\n");
        assert_eq!(e.input("nhiao")[0].text, "你好");
    }

    #[test]
    fn missing_last_letter_of_a_middle_syllable() {
        // zhomoyiqi：zhou 的 u 漏按了。以前只补音节中间漏的键，zho 读不成音节，「周末一起」拼不出来，
        // 第一个是硬读的「这 o 末一起」
        let e = engine(concat!(
            "zhou mo\t周末\t500000\n",
            "yi qi\t一起\t800000\n",
            "zhou\t周\t100000\n",
            "zhe\t这\t900000\n",
            "mo\t末\t50000\n",
            "yi\t一\t500000\n",
            "qi\t起\t100000\n",
        ));
        let texts: Vec<String> = e.input("zhomoyiqi").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("周末一起"), "{texts:?}");
        // 最后一个音节漏的照旧交给补全，不当纠错：zhoumoyiq 第一个是照着打的
        let first = &e.input("zhoumoyiq")[0];
        assert_eq!((first.text.as_str(), first.features.typo_count), ("周末一起", 0.0));
        // 照着打读得通的不受影响
        let e = engine("ni hao\t你好\t500000\nnin hao\t您好\t300000\nni\t你\t100000\nhao\t好\t100000\n");
        assert_eq!(e.input("nihao")[0].text, "你好");
    }

    #[test]
    fn missing_first_letter_of_a_later_syllable() {
        // nihifanlema：chi 的 c 漏按了。以前音节开头漏的不补，hi 只能补成 hai、hui（中间漏按），第一个是「你还反了吗」
        let e = engine(concat!(
            "ni\t你\t500000\n",
            "chi fan\t吃饭\t300000\n",
            "chi\t吃\t100000\n",
            "fan\t饭\t100000\n",
            "fan\t反\t50000\n",
            "hai\t还\t300000\n",
            "le\t了\t800000\n",
            "ma\t吗\t500000\n",
        ));
        let texts: Vec<String> = e.input("nihifanlema").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("你吃饭了吗"), "{texts:?}");
        // 第一个音节开头漏的不补
        let texts: Vec<String> = e.input("ifan").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t.contains("吃饭")), "{texts:?}");
        // 前面是读得通的 pin 再加 g 时不补 g：ping | [g]uo 就是前后鼻音的读法，「苹果」由模糊音兜底给，不算纠错
        let e = engine("pin\t品\t50000\nguo\t过\t500000\nping guo\t苹果\t2000000\n");
        let found = e.input("pinguo");
        let apple = found.iter().find(|c| c.text == "苹果");
        assert!(
            apple.is_some_and(|c| c.features.typo_count == 0.0 && c.features.fuzzy),
            "{:?}",
            found.iter().map(|c| (&c.text, c.features.typo_count, c.features.fuzzy)).collect::<Vec<_>>()
        );
        // 前一个音节连上这串字母本身就是个音节时不补：jiu 不拆成 ji | [x]u（继续）
        let e = engine("jiu\t就\t500000\nji\t几\t300000\nji xu\t继续\t2000000\n");
        let texts: Vec<String> = e.input("jiu").into_iter().map(|c| c.text).collect();
        assert!(!texts.iter().any(|t| t == "继续"), "{texts:?}");
    }

    #[test]
    fn one_typo_word_follows_a_sentence_of_single_characters() {
        // tianqu：第一名「天 | 去」是两个单字硬凑的，纠一处错（u 当 i）就是「天气」，排第二
        let e = engine("tian\t天\t100000\nqu\t去\t100000\ntian qi\t天气\t1000000\n");
        let texts: Vec<String> = e.input("tianqu").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("天去"), "{texts:?}");
        assert_eq!(texts.get(1).map(String::as_str), Some("天气"), "{texts:?}");
    }

    #[test]
    fn one_typo_word_follows_a_stitched_sentence() {
        // gongtongjingu（b 按成了旁边的 g）：照着打是「共同 | 筋骨」，不全是单字，可字连起来也不是词；
        // 纠一处错就是「共同进步」，排在句首词「共同」后面，以前排在所有单字后面（第一页没有）
        let e = engine(concat!(
            "gong tong\t共同\t500000\n",
            "jin gu\t筋骨\t20000\n",
            "jin bu\t进步\t30000\n",
            "gong tong jin bu\t共同进步\t400000\n",
            "gong\t共\t100000\n",
            "gong\t工\t90000\n",
            "gong\t公\t80000\n",
            "gong\t功\t70000\n",
            "gong\t攻\t60000\n",
            "gong\t供\t50000\n",
            "gong\t宫\t40000\n",
            "gong\t弓\t30000\n",
            "gong\t躬\t20000\n",
            "tong\t同\t100000\n",
            "jin\t进\t100000\n",
            "gu\t骨\t50000\n",
            "bu\t步\t50000\n",
        ));
        let texts: Vec<String> = e.input("gongtongjingu").into_iter().map(|c| c.text).collect();
        assert_eq!(texts.first().map(String::as_str), Some("共同筋骨"), "{texts:?}");
        let at = texts.iter().position(|t| t == "共同进步");
        assert!(at.is_some_and(|i| i <= 2), "{texts:?}");
    }

    #[test]
    fn exact_word_is_not_overridden_by_completion_or_typo() {
        // 重点的词频比种地高 20 倍，补全（zhongdi -> zhong dian）的分数会比精确词高
        let e = engine(concat!(
            "zhong dian\t重点\t500988\n",
            "zhong di\t种地\t25085\n",
            "zhong\t中\t900000\n",
            "di\t地\t800000\n",
            "ka\t卡\t402256\n",
            "kan\t看\t1500000\n",
            "zhong guo\t中国\t500000\n",
            "gu\t骨\t90000\n",
            "shi\t是\t9000000\n",
            "dan\t但\t900000\n",
            "shi dan\t实弹\t3175\n",
            "shi dang\t适当\t300000\n",
            "ta\t他\t3000000\n",
            "ta me\t他么\t333\n",
            "ta men\t他们\t3000000\n",
        ));
        let texts =
            |input: &str| -> Vec<String> { e.input(input).into_iter().map(|c| c.text).collect() };
        let zhongdi = texts("zhongdi");
        assert_eq!(zhongdi[0], "种地", "{zhongdi:?}");
        assert!(
            zhongdi.iter().any(|t| t == "重点"),
            "补全仍然在候选里：{zhongdi:?}"
        );
        assert_eq!(texts("ka")[0], "卡");
        // 整个输入是一个词时，单字凑出来的（是 | 但）也不能压过它
        assert_eq!(texts("shidan")[0], "实弹");
        // 精确结果只是单字拼凑（中 | 骨）时用户多半没打完，补全照常排第一
        assert_eq!(texts("zhonggu")[0], "中国");
        // 生僻词（词频低于下限）不受保护
        assert_eq!(texts("tame")[0], "他们");
    }

    #[test]
    fn prefix_candidates_do_not_split_a_syllable() {
        let e = engine(concat!(
            "dan\t但\t900000\n",
            "da\t大\t900000\n",
            "ni hao\t你好\t100000\n",
            "ni\t你\t900000\n",
            "zhong guo\t中国\t500000\n",
        ));
        let dan: Vec<String> = e.input("dan").into_iter().map(|c| c.text).collect();
        assert!(!dan.iter().any(|t| t == "大"), "单音节不出句首词：{dan:?}");
        let long = e.input("nihaozhongguo");
        assert_eq!(long[0].text, "你好中国");
        let head = long
            .iter()
            .position(|c| c.text == "你好")
            .expect("应当有句首词 你好");
        assert!(
            head <= 1,
            "{:?}",
            long.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        assert!(long.len() <= e.config.max_candidates.max(1));
    }

    /// 句首候选用掉的输入必须正好是它自己的拼音：带隔音符、双拼都一样。
    #[test]
    fn head_candidates_consume_exactly_their_own_pinyin() {
        let tsv = concat!(
            "xi an\t西安\t500000\n",
            "shi\t市\t900000\n",
            "ji chang\t机场\t500000\n",
            "xi\t西\t400\n",
            "an\t安\t300\n",
            "ji\t机\t300\n",
            "chang\t场\t300\n",
            "wo men\t我们\t900000\n",
            "de\t的\t900000\n",
            "wo\t我\t900000\n",
            "xi huan\t喜欢\t500000\n",
        );
        let mut e = engine(tsv);
        e.set_max_candidates(60);
        for input in ["xianshijichang", "xi'an'shi'ji'chang", "xi'anshi'jichang"] {
            let list = e.input(input);
            let heads: Vec<&Candidate> = list.iter().filter(|c| c.consumed < input.len()).collect();
            assert!(heads.iter().any(|c| c.text == "西安市"), "{input}: 缺句首候选 西安市");
            assert!(heads.iter().any(|c| c.text == "西安"), "{input}: 缺句首词 西安");
            for c in heads {
                let used = input[..c.consumed].replace('\'', "");
                assert_eq!(used, c.pinyin.replace(' ', ""), "{input}: {} 用掉了 {used}", c.text);
            }
        }
        // 小鹤双拼：每个音节两个键，解码出来的全拼音节之间都有隔音符
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(crate::shuangpin::Scheme::Xiaohe);
        let input = "womfdewoxihr";
        let list = e.input(input);
        assert_eq!(list[0].text, "我们的我喜欢");
        let heads: Vec<&Candidate> = list.iter().filter(|c| c.consumed < input.len()).collect();
        assert!(heads.iter().any(|c| c.text == "我们"), "缺句首词 我们");
        for c in heads {
            assert_eq!(
                c.consumed,
                2 * c.pinyin.split_whitespace().count(),
                "{} 用掉了 {:?}",
                c.text,
                &input[..c.consumed]
            );
        }
    }

    /// 换一种切法才对得上的长词（jieran 切成 ji er an 的「己二胺」）不能压过自然切法的常用词（截然）。
    #[test]
    fn long_word_from_another_split_does_not_beat_common_word() {
        let mut e = engine(concat!(
            "jie ran\t截然\t52375\n",
            "jie\t介\t90000\n",
            "ran\t然\t900000\n",
            "ji er an\t己二胺\t760\n",
            "ji\t几\t900000\n",
            "er\t二\t900000\n",
            "an\t安\t900000\n",
        ));
        e.set_max_candidates(100);
        let list: Vec<String> = e.input("jieran").into_iter().map(|c| c.text).collect();
        assert_eq!(list[0], "截然", "{list:?}");
        let at = |w: &str| list.iter().position(|t| t == w);
        assert!(at("己二胺") > at("截然"), "{list:?}");
    }

    /// 双拼的音节边界由键对定死：句首词用掉的键数必须是音节数的两倍，不出换切法的词
    /// （ie il ce = che chuang ce，「撤出」che chu 只用掉 ie 两个键，选了会多上屏一个字）。
    #[test]
    fn shuangpin_heads_never_resplit_syllables() {
        let mut e = engine(concat!(
            "che\t车\t900000\n",
            "che\t撤\t90000\n",
            "chuang\t窗\t900000\n",
            "ce\t测\t900000\n",
            "che chu\t撤出\t50000\n",
            "chu\t出\t900000\n",
            "chuang ce\t窗测\t10\n",
        ));
        e.set_max_candidates(200);
        e.set_shuangpin(true);
        e.set_shuangpin_scheme(crate::shuangpin::Scheme::Xiaohe);
        let input = "ieilce";
        for c in e.input(input).iter().filter(|c| c.consumed < input.len()) {
            assert_eq!(
                c.consumed,
                2 * c.pinyin.split_whitespace().count(),
                "{} [{}] 用掉了 {:?}",
                c.text,
                c.pinyin,
                &input[..c.consumed]
            );
        }
    }

    /// 整个输入对得上的词库词（同音词）全部排在句首词和单字前面，不受束搜索名额限制。
    #[test]
    fn exact_homophones_come_before_head_candidates() {
        let mut tsv = String::from("tong\t同\t900000\ntong\t通\t800000\nde\t的\t9000000\n");
        for i in 0..60 {
            tsv.push_str(&format!("tong de\t同音{i}\t{}\n", 5000 - i));
        }
        // 纠错能凑出来的高频词（t 和 y 相邻）：以前它们占掉名额，把上面的词挤到单字后面
        for i in 0..40 {
            tsv.push_str(&format!("yong de\t用的{i}\t{}\n", 900000 - i));
        }
        let mut e = engine(&tsv);
        e.set_max_candidates(300);
        let input = "tongde";
        let list = e.input(input);
        let first_head = list
            .iter()
            .position(|c| c.consumed < input.len())
            .expect("应当有句首的单字");
        for i in 0..60 {
            let word = format!("同音{i}");
            let at = list.iter().position(|c| c.text == word);
            assert!(
                at.is_some_and(|at| at < first_head),
                "{word} 在第 {at:?} 位，第一个单字在第 {first_head} 位"
            );
        }
        // 上限小的时候同音词也优先留下，不是先留单字
        e.set_max_candidates(20);
        let list = e.input(input);
        assert!(list.len() <= 20);
        assert!(list.iter().filter(|c| c.text.starts_with("同音")).count() >= 15, "{list:?}");
    }

    /// 三个音节以上、整个输入正好是一个词库词：排在几个词拼出来的候选前面，不看词频。
    #[test]
    fn long_exact_word_beats_stitched_sentence() {
        let e = engine(concat!(
            "qi dong\t启动\t500000\n",
            "qi\t其\t900000\n",
            "qi\t器\t5000\n",
            "dong\t动\t50000\n",
            "qi dong qi\t启动器\t100\n",
        ));
        let list = e.input("qidongqi");
        assert_eq!(list[0].text, "启动器", "{:?}", list.iter().map(|c| &c.text).collect::<Vec<_>>());
        // 「启动其」和它只差最后一个字，三个音节的整句照旧不留；要它的选句首的「启动」再选「其」
        assert!(list.iter().any(|c| c.text == "启动"), "{:?}", list.iter().map(|c| &c.text).collect::<Vec<_>>());
    }

    #[test]
    fn later_pages_list_every_homophone_and_head_word() {
        let mut tsv = String::new();
        for i in 0..40 {
            tsv.push_str(&format!("shi\t字{i}\t{}\n", 1000 - i));
        }
        tsv.push_str("shi jie\t世界\t9000\nshi jie\t视界\t50\njie\t界\t500\n");
        let mut e = engine(&tsv);
        e.set_max_candidates(300);
        let one: Vec<String> = e.input("shi").into_iter().map(|c| c.text).collect();
        for i in 0..40 {
            assert!(one.contains(&format!("字{i}")), "缺 字{i}: {one:?}");
        }
        let two = e.input("shijie");
        assert_eq!(two[0].text, "世界");
        let texts: Vec<&str> = two.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"视界"), "{texts:?}");
        // 翻到后面能选第一个音节的任意一个字，只用掉 shi
        let head = two.iter().find(|c| c.text == "字39").expect("单字在后面");
        assert_eq!(head.consumed, 3);

        let mut off = engine(&tsv);
        off.set_max_candidates(300);
        off.config.more_candidates = false;
        assert!(off.input("shi").len() < 40);
    }

    #[test]
    fn raw_candidate_survives_a_full_list() {
        let mut e = engine(concat!(
            "he\t和\t9000\nhe\t何\t8000\nhe\t合\t7000\n",
            "lo\t咯\t500\nluo\t落\t400\n",
        ));
        e.set_max_candidates(3);
        // hrlo 不是拼音（r 是 e 的邻键），中文全靠纠错，列表还是满的
        let c = e.input("hrlo");
        assert!(
            c.iter().any(|x| x.text == "hrlo"),
            "原始串不该被截掉: {:?}",
            c.iter().map(|x| &x.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn full_pinyin_does_not_add_raw_candidate() {
        let e = default_engine();
        assert!(
            !e.input("nihao").iter().any(|c| c.text == "nihao"),
            "完整覆盖时不应插入原始拼音串"
        );
    }

    #[test]
    fn traditional_candidates() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("zhong guo\t中国\t8000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.install_converter(Converter::from_tsv_str("国\t國\n").unwrap());
        assert_eq!(e.input("zhongguo")[0].text, "中国");
        e.set_traditional(true);
        assert_eq!(e.input("zhongguo")[0].text, "中國");
        // 分词不转，还是词库里的写法（学词、记搭配用）
        assert_eq!(e.input("zhongguo")[0].words[0].text, "中国");
    }

    #[test]
    fn traditional_phrase_candidates() {
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "tou fa\t头发\t8000\ngan jing\t干净\t8000\nruan jian\t软件\t8000\n",
            )
            .unwrap(),
        );
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let mut e = Engine::new(lexicon, lm);
        e.install_converter(
            Converter::from_tsv_str(
                "发\t發\n干\t幹\n头\t頭\n净\t淨\n软\t軟\n头发\t頭髮\n干净\t乾淨\n软件\t軟體\n",
            )
            .unwrap(),
        );
        e.set_traditional(true);
        assert_eq!(e.input("toufa")[0].text, "頭髮");
        assert_eq!(e.input("ganjing")[0].text, "乾淨");
        // 词组可以换成台湾用语，字数也可以不同
        assert_eq!(e.input("ruanjian")[0].text, "軟體");
        assert_eq!(e.input("ruanjian")[0].words[0].text, "软件");
    }

    #[test]
    fn auto_learn_promotes_word() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let e = Engine::new(lexicon, lm);

        // 词库里没有「我特」，初始只能拿到原始串
        assert!(!e.input("wote").iter().any(|c| c.text == "我特"));

        // 选不够次数不学
        e.record_selection_with_pinyin("我特", Some("wo te"));
        e.record_selection_with_pinyin("我特", Some("wo te"));
        assert!(!e.input("wote").iter().any(|c| c.text == "我特"));

        // 第三次达到阈值
        e.record_selection_with_pinyin("我特", Some("wo te"));
        assert_eq!(e.user_words().len(), 1);
        assert!(
            e.input("wote").iter().any(|c| c.text == "我特"),
            "自动学习后应当能打出 我特"
        );
    }

    fn shuangpinge_engine() -> Engine {
        engine(
            "shuang\t双\t10000\nshuang\t霜\t500\npin\t拼\t8000\npin\t频\t500\n\
             ge\t个\t20000\nge\t阁\t300\nshuang pin\t双拼\t3000\n",
        )
    }

    #[test]
    fn composed_word_is_learned_on_second_use() {
        // 以前分几次选出来的词用一次就收进用户词库，挑错一个字（你好事竣）也成了用户词：
        // 现在第一次只记成候选新词，30 天里第二次这样拼出来才收
        let e = shuangpinge_engine();
        assert!(!e.input("shuangpinge").iter().any(|c| c.text == "霜频阁"));
        let day = 24 * 3600 * 1000;
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        assert!(e.user_words().is_empty(), "第一次只是候选新词");
        assert!(e.is_new_word("霜频阁"));
        e.record_composed_word_at("霜频阁", "shuang pin ge", 20 * day);
        assert_eq!(e.user_words().len(), 1, "30 天里第二次就收");
        assert!(!e.is_new_word("霜频阁"));
        assert_eq!(e.input("shuangpinge")[0].text, "霜频阁");

        // 第二次直接选了整个词（学到的搭配让它排上来了）也算
        let e = shuangpinge_engine();
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        e.record_selection_with_pinyin_at("霜频阁", Some("shuang pin ge"), 2 * day);
        assert_eq!(e.user_words().len(), 1);

        // 隔了 30 天以上：重新算第一次
        let e = shuangpinge_engine();
        e.record_composed_word_at("霜频阁", "shuang pin ge", day);
        e.record_composed_word_at("霜频阁", "shuang pin ge", 40 * day);
        assert!(e.user_words().is_empty());
        assert!(e.is_new_word("霜频阁"));
    }

    #[test]
    fn auto_learn_uses_decayed_heat() {
        // 很久以前零零散散选过的不算数：每隔 60 天选一次，热度一直到不了 3
        let e = engine("ni hao\t你好\t10000\n");
        let day = 24 * 3600 * 1000;
        for i in 0..5 {
            e.record_selection_with_pinyin_at("我特", Some("wo te"), i * 60 * day);
        }
        assert!(e.user_words().is_empty(), "{:?}", e.user_words());
        // 一天里选三次就够
        for i in 0..3 {
            e.record_selection_with_pinyin_at("沃特", Some("wo te"), 400 * day + i);
        }
        assert_eq!(e.user_words().len(), 1);
    }

    #[test]
    fn one_old_pick_stops_promoting() {
        // 误选一次的词以前会一直排第一（热度衰减没有下限）；热度掉到半次以下就不再提前。
        // 频次差得远，排序特征里的热度本身翻不过来，排第一靠的是「上次选过的放第一」
        let e = engine("shi jian\t时间\t9000\nshi jian\t事件\t800\n");
        e.record_selection_at("事件", 0);
        let day = 24 * 3600 * 1000;
        assert_eq!(e.input_at("shijian", day)[0].text, "事件", "刚选过的提前");
        assert_eq!(e.input_at("shijian", 29 * day)[0].text, "事件", "一个月以内还提前");
        assert_eq!(e.input_at("shijian", 45 * day)[0].text, "时间", "一个半月以后回到原位");
    }

    #[test]
    fn undo_learning_rolls_back_one_selection() {
        let e = shuangpinge_engine();
        e.add_user_word("wo te", "我特", 5000.0).unwrap();
        e.record_selection("我特");
        e.set_context("我特");
        let start = e.learn_mark();
        // 选够次数自动收词、学搭配、记候选新词
        for _ in 0..3 {
            e.record_selection_with_pinyin("双拼", Some("shuang pin"));
        }
        e.record_composed_word("霜频阁", "shuang pin ge");
        let end = e.learn_mark();
        assert!(e.user_words().iter().any(|(_, w, _)| w == "双拼"));
        assert!(e.pair_count() >= 1);
        assert!(e.is_new_word("霜频阁"));
        assert!(e.undo_learning(start, end));
        assert_eq!(e.history_count("双拼"), 0);
        assert_eq!(e.history_count("霜频阁"), 0);
        assert!(!e.is_new_word("霜频阁"));
        assert_eq!(e.pair_count(), 0, "我特 -> 双拼 退掉");
        let words: Vec<String> = e.user_words().into_iter().map(|(_, w, _)| w).collect();
        assert_eq!(words, ["我特"], "自动收的退掉，原来的用户词不动");
        assert_eq!(e.history_count("我特"), 1, "之前的学习不动");
        assert!(!e.undo_learning(start, end), "撤销过的不再撤销");

        // 撤销以后又被别处学过的不动
        let start = e.learn_mark();
        e.record_selection("双拼");
        let end = e.learn_mark();
        e.record_selection("双拼");
        e.undo_learning(start, end);
        assert_eq!(e.history_count("双拼"), 2, "后来又选的一次在，撤销不去碰");
    }

    #[test]
    fn long_composed_sentence_still_needs_repeats() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let e = Engine::new(lexicon, lm);
        // 先选句首词再选剩下的长句：不当造词，一次不进词库
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        assert!(e.user_words().is_empty());
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        e.record_composed_word("我今天去学校了", "wo jin tian qu xue xiao le");
        assert_eq!(e.user_words().len(), 1);
    }

    #[test]
    fn composed_word_respects_auto_learn_off() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let config = EngineConfig {
            auto_learn: false,
            ..EngineConfig::default()
        };
        let e = Engine::new(lexicon, lm).with_config(config);
        e.record_composed_word("我特", "wo te");
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn auto_learn_can_be_disabled() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("ni hao\t你好\t10000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let config = EngineConfig {
            auto_learn: false,
            ..EngineConfig::default()
        };
        let e = Engine::new(lexicon, lm).with_config(config);
        for _ in 0..5 {
            e.record_selection_with_pinyin("我特", Some("wo te"));
        }
        assert!(e.user_words().is_empty());
    }

    #[test]
    fn context_disambiguates_homophones() {
        // 同一拼音，两个候选：先（高频）、西安（低频）
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t50000\nxi an\t西安\t1000\n").unwrap());
        // TSV 加载器会把二元组计数也记进一元，所以这里额外给「先」补一条
        // 高频搭配，让它在**没有上下文**时仍然靠词频胜出。
        let lm: Arc<dyn LanguageModel> = Arc::new(
            BigramLm::from_bigram_tsv_str("我\t西安\t9990\n我\t先\t10\n先\t的\t100000\n").unwrap(),
        );
        let e = Engine::new(lexicon, lm);

        // 没有上下文时，词频决定：先
        assert_eq!(e.input("xian")[0].text, "先");

        // 有上下文「我」之后，语言模型应当把 西安 顶上来
        e.set_context("我");
        assert_eq!(e.input("xian")[0].text, "西安", "上下文应当消除同音词歧义");
    }

    #[test]
    fn arpa_context_disambiguates() {
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t50000\nxi an\t西安\t1000\n").unwrap());
        let arpa = "\\data\\\nngram 1=3\nngram 2=2\n\n\\1-grams:\n-1.0\t我\n-1.0\t先\n-1.0\t西安\n\n\\2-grams:\n-0.01\t我 西安\n-4.0\t我 先\n\n\\end\\\n";
        let lm: Arc<dyn LanguageModel> =
            Arc::new(ArpaLm::from_arpa_str(arpa).expect("ARPA 解析失败"));
        let e = Engine::new(lexicon, lm);
        assert_eq!(e.input("xian")[0].text, "先");
        e.set_context("我");
        assert_eq!(e.input("xian")[0].text, "西安");
    }

    #[test]
    fn context_uses_last_character() {
        // 中文上下文通常没有空格，必须能退到「最后一个字」去查 bigram
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("shi\t是\t50000\nshi\t事\t30000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(
            BigramLm::from_bigram_tsv_str(
                "做\t事\t9990\n做\t是\t10\n是\t的\t100000\n事\t的\t100000\n",
            )
            .unwrap(),
        );
        let e = Engine::new(lexicon, lm);
        assert_eq!(e.input("shi")[0].text, "是");

        e.set_context("我今天做");
        assert_eq!(
            e.input("shi")[0].text,
            "事",
            "多字上下文应当用最后一个字查二元组"
        );
    }

    #[test]
    fn completion_does_not_extend_unknown_head() {
        // shesh：只能是 she + sh*，不能把 shesh 整体当成能解析的头
        let e = engine("she shi\t设施\t500\nshe\t设\t100\n");
        assert!(e.input("shesh").iter().any(|c| c.text == "设施"));
    }

    #[test]
    fn completion_extends_the_last_syllable() {
        // 「shesh」尾巴是 sh，应当能补成 设施(she shi)
        let lexicon: Arc<dyn Lexicon> = Arc::new(
            MemoryLexicon::from_tsv_str(
                "she shi\t设施\t9000\nshe sha\t射杀\t500\nshe shou\t射手\t400\n",
            )
            .unwrap(),
        );
        let e = Engine::new(lexicon, Arc::new(BigramLm::default()));
        let list = e.input("shesh");
        assert!(
            list.iter().take(3).any(|c| c.text == "设施"),
            "应当补出 设施: {:?}",
            list.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn input_xian() {
        let e = default_engine();
        let cands = e.input("xian");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"先"), "{:?}", texts);
        assert!(texts.contains(&"西安"), "{:?}", texts);
    }

    #[test]
    fn apostrophe_does_not_yield_xian_word() {
        let e = default_engine();
        let cands = e.input("xi'an");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"西安"), "{:?}", texts);
        // 强制切分后不应再出现单音节 xian 对应的 先。
        assert!(!texts.contains(&"先"), "{:?}", texts);
    }

    #[test]
    fn jianpin_fallback() {
        let e = default_engine();
        let cands = e.input("zg");
        assert!(cands.iter().any(|c| c.text == "中国"), "{:?}", cands);
    }

    #[test]
    fn single_initial_pins_the_common_char_first() {
        // #156：只打 l，词频更高的「来」「里」不能排在「了」前面；选过别的字也不换掉第一个
        let e = engine(concat!(
            "lai\t来\t14837007\n",
            "li\t里\t7329328\n",
            "le\t了\t3481243\n",
            "liao\t了\t999\n",
            "ba\t把\t3798288\n",
            "bu\t不\t2985809\n",
            "fa\t发\t3000000\n",
            "fang\t放\t4000000\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(texts("l")[0], "了", "{:?}", texts("l"));
        assert_eq!(texts("b")[0], "不", "{:?}", texts("b"));
        // 没列的声母照词频
        assert_eq!(texts("f")[0], "放", "{:?}", texts("f"));
        // 打全的拼音不受影响
        assert_eq!(texts("lai")[0], "来");
        for _ in 0..5 {
            e.record_selection("来");
        }
        let l = texts("l");
        assert_eq!(&l[..2], ["了", "来"], "选过的字排第二，第一个不变：{l:?}");
    }

    #[test]
    fn strongly_picked_char_becomes_first_and_goes_back() {
        // #156：这几天一直在打「赖」（礼单），l 的首选跟着变成「赖」；不再选它、又选回「了」以后回去
        let e = engine(concat!(
            "lai\t来\t14837007\n",
            "le\t了\t3481243\n",
            "lai\t赖\t200000\n",
            "ma\t吗\t100000\n",
            "ma\t骂\t1\n",
        ));
        let texts = |raw: &str, at: u64| e.input_at(raw, at).into_iter().map(|c| c.text).collect::<Vec<_>>();
        for t in 0..8 {
            e.record_selection_at("赖", t);
        }
        assert_eq!(texts("l", 100)[0], "赖", "{:?}", texts("l", 100));
        assert_eq!(texts("lai", 100)[0], "赖", "打全的拼音也一样");
        // 又常选「了」：「赖」不再是它的两倍以上，首选回到「了」
        for t in 200..205 {
            e.record_selection_at("了", t);
        }
        assert_eq!(texts("l", 300)[0], "了", "{:?}", texts("l", 300));
        // 选几次的生僻字还是排第二（#161）
        for t in 0..4 {
            e.record_selection_at("骂", t);
        }
        assert_eq!(&texts("ma", 100)[..2], ["吗", "骂"]);
    }

    #[test]
    fn polyphonic_char_heat_stays_with_its_reading() {
        // #318：用 he 天天选「和」，打 huo 时「和」不该被当成最近常选的字顶到「或」前面
        let lexicon = concat!(
            "he\t和\t9000000\n",
            "huo\t活\t3000000\n",
            "huo\t或\t1000000\n",
            "huo\t和\t50000\n",
        );
        let e = engine(lexicon);
        let texts = |e: &Engine, raw: &str, at: u64| e.input_at(raw, at).into_iter().map(|c| c.text).collect::<Vec<_>>();
        for t in 0..20 {
            e.record_selection_with_pinyin_at("和", Some("he"), t);
        }
        assert_eq!(texts(&e, "he", 100)[0], "和");
        assert_ne!(texts(&e, "huo", 100)[0], "和", "{:?}", texts(&e, "huo", 100));
        // 在 huo 下常选「或」，首选就是「或」
        for t in 100..108 {
            e.record_selection_with_pinyin_at("或", Some("huo"), t);
        }
        assert_eq!(texts(&e, "huo", 200)[0], "或", "{:?}", texts(&e, "huo", 200));
        // 只打声母照旧按字：常选的「和」还是排第一（#156 那条不变）
        assert_eq!(texts(&e, "h", 200)[0], "和");

        // 只按字记的热度（以前学的、不知道怎么打的）算在最常用的读音上：和 he；不管先按哪个读音再选一次
        let e = engine(lexicon);
        for t in 0..8 {
            e.record_selection_at("或", t);
            e.record_selection_at("和", t);
        }
        assert_eq!(texts(&e, "huo", 9)[0], "或", "{:?}", texts(&e, "huo", 9));
        e.record_selection_with_pinyin_at("和", Some("huo"), 10);
        assert_eq!(texts(&e, "huo", 20)[..2], ["或", "和"], "在 huo 里点过一次：找过的字排第二，不把 he 的热度带过来");
        assert!((e.history_heat("和(huo)", 20) - 1.0).abs() < 1e-3);
        assert!((e.history_heat("和", 20) - 9.0).abs() < 1e-3, "词本身那条是总数");
        // 撤销学习连按读音记的一起退回去
        let mark = e.learn_mark();
        e.record_selection_with_pinyin_at("和", Some("huo"), 30);
        assert!(e.history_heat("和(huo)", 30) > 1.5);
        assert!(e.undo_learning(mark, e.learn_mark()));
        assert!((e.history_heat("和(huo)", 30) - 1.0).abs() < 1e-3);
        // 忘掉这个字：按读音记的也去掉
        assert!(e.forget_word("和"));
        assert_eq!(e.history_heat("和(huo)", 30), 0.0);
        assert_eq!(e.history_heat("和", 30), 0.0);
        assert!(e.history_heat("或", 30) > 0.0);
    }

    #[test]
    fn learned_pairs_stay_with_their_reading() {
        // 天天打「我 和（he）」：接着「我」打 huo，「和」不能靠这个搭配排上来
        let e = engine(concat!(
            "wo\t我\t9000000\n",
            "he\t和\t6252031\n",
            "huo\t或\t8967870\n",
            "huo\t活\t1317244\n",
            "huo\t火\t1180390\n",
            "huo\t和\t4126\n",
        ));
        let texts = |raw: &str, at: u64| e.input_at(raw, at).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let before = texts("huo", 0);
        assert_eq!(before, ["或", "活", "火", "和"]);
        let mut at = 0;
        for _ in 0..30 {
            for (word, raw, context) in [("我", "wo", ""), ("和", "he", "我")] {
                at += 1;
                e.set_context(context);
                e.input_at(raw, at);
                e.record_selection_with_pinyin_at(word, Some(raw), at);
            }
        }
        e.record_selection_with_pinyin_at("我", Some("wo"), at);
        e.set_context("我");
        assert_eq!(texts("he", at)[0], "和");
        assert_eq!(texts("huo", at), before, "huo 的候选和没学过时一模一样");
        // 整句里也一样
        e.set_context("");
        assert_eq!(texts("wohuo", at)[0], "我或", "{:?}", texts("wohuo", at));
        assert_eq!(texts("wohe", at)[0], "我和");
        // 真在 huo 里常选「和」（和面）：这种读音自己学到的照样有用
        for _ in 0..8 {
            at += 1;
            e.set_context("我");
            e.input_at("huo", at);
            e.record_selection_with_pinyin_at("和", Some("huo"), at);
            e.record_selection_with_pinyin_at("我", Some("wo"), at);
        }
        assert_eq!(texts("huo", at)[0], "和", "{:?}", texts("huo", at));
    }

    #[test]
    fn words_with_two_readings_learn_separately() {
        // 同行（tong hang）选得再多，打 tongxing 时也不能顶掉「同性」
        let e = engine(concat!(
            "tong\t同\t900000\n",
            "hang\t行\t500000\n",
            "xing\t行\t800000\n",
            "tong hang\t同行\t210149\n",
            "tong xing\t同行\t100\n",
            "tong xing\t同性\t300000\n",
            "tong xing\t通行\t200000\n",
        ));
        let texts = |raw: &str| e.input_at(raw, 100).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let before = texts("tongxing");
        for t in 0..20 {
            e.record_selection_with_pinyin_at("同行", Some("tong hang"), t);
        }
        assert_eq!(texts("tonghang")[0], "同行");
        assert_eq!(texts("tongxing"), before);
        // 只打声母的 t x：对得上的是 tong xing
        e.record_selection_with_pinyin_at("同行", Some("t x"), 30);
        assert!(e.history_heat("同行(tong xing)", 30) > 0.9);
    }

    #[test]
    fn heat_moved_to_the_wrong_reading_by_older_versions_is_ignored() {
        // 0.7.16–0.7.18：升级后头一回在 huo 里点到「和」，用 he 攒的热度全算给了 huo（w 和|huo），
        // 之后「和」就一直排在「或」前面。读这样的 history.tsv：按字的总数算回 he，huo 不受影响
        let e = engine("he\t和\t6252031\nhe\t何\t900000\nhuo\t或\t8967870\nhuo\t活\t1317244\nhuo\t和\t4126\n");
        let dir = std::env::temp_dir().join(format!("wowtype-old-reading-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        let now = now_ms();
        let text = format!(
            "# wowtype 用户输入习惯 v1\nw\t和\t60\t{now}\nw\t和|\t60\t{now}\nw\t和|huo\t59\t{now}\nw\t和|he\t1\t{now}\nw\t或\t3\t{now}\n"
        );
        std::fs::write(&path, text).unwrap();
        e.load_history(&path).unwrap();
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(texts("huo")[..3], ["或", "活", "和"], "{:?}", texts("huo"));
        assert_eq!(texts("he")[0], "和");
        e.save_history(&path).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains('|'), "旧写法的不再存");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn common_readings_do_not_rewrite_the_user_dictionary() {
        // 「还」hai、huan 词库里都比学到的频次高：收进用户词库不会更靠前，还要每次换读音重建词典
        let e = engine("hai\t还\t6776145\nhuan\t还\t406569\nhuan\t换\t996459\nhuo\t和\t4126\nhe\t和\t6252031\n");
        for t in 0..6 {
            e.record_selection_with_pinyin_at("还", Some("hai"), t);
            e.record_selection_with_pinyin_at("还", Some("huan"), t);
        }
        assert!(e.lexicon().entry("还").is_none());
        // 在 huo 里误点一次「和」：看的是这种读音选过几次，不因为 he 选得多就收
        for t in 0..20 {
            e.record_selection_with_pinyin_at("和", Some("he"), t);
        }
        e.record_selection_with_pinyin_at("和", Some("huo"), 30);
        assert!(e.lexicon().entry("和").is_none());
    }

    #[test]
    fn single_letters_and_dead_syllables_still_give_candidates() {
        // 以前这几种输入一个候选都没有：
        // - 单独的 r 被当成儿化标记，整个输入报错
        // - hm 能切成叹词音节，可词库里没有 hm 的词，也不去试简拼
        // - qv、xv、yv 是扩展音节，词库却记在 qu、xu、yu 下面
        let e = engine(concat!(
            "ren\t人\t50000\n",
            "ri\t日\t30000\n",
            "hou mian\t后面\t20000\n",
            "hao ma\t好吗\t10000\n",
            "qu\t去\t80000\n",
            "xu yao\t需要\t40000\n",
            "yu\t与\t30000\n",
            "ju zi\t句子\t9000\n",
            "quan bu\t全部\t9000\n",
            "hua\t花\t9000\n",
            "lv\t绿\t9000\n",
            "lu\t路\t9000\n",
        ));
        let has = |raw: &str, want: &str| {
            let c = e.input(raw);
            assert!(c.iter().any(|c| c.text == want), "{raw} 应有 {want}：{:?}", c.iter().map(|c| &c.text).collect::<Vec<_>>());
        };
        has("r", "人");
        has("r", "日");
        has("hm", "后面");
        has("hm", "好吗");
        has("qv", "去");
        has("xvyao", "需要");
        has("yv", "与");
        has("jvzi", "句子");
        has("qvanbu", "全部");
        // 儿化照旧
        has("hua'r", "花");
        // lv 还是绿，不变成路
        assert_eq!(e.input("lv").first().map(|c| c.text.as_str()), Some("绿"));
    }

    #[test]
    fn mixed_full_and_initial_only_syllables() {
        // 有的音节只打声母（省略韵母）：k yi -> 可以，yong z wen -> 用中文
        let e = engine(concat!(
            "ke yi\t可以\t50000\n",
            "ke\t可\t20000\n",
            "kui\t亏\t3000\n",
            "yi\t一\t100000\n",
            "yong\t用\t30000\n",
            "zhong wen\t中文\t20000\n",
            "zheng wen\t正文\t2000\n",
            "zen\t怎\t5000\n",
            "wen\t文\t10000\n",
        ));
        assert_eq!(e.input("kyi")[0].text, "可以");
        assert_eq!(e.input("yongzwen")[0].text, "用中文");
        // 打全了照旧
        assert_eq!(e.input("keyi")[0].text, "可以");
        assert_eq!(e.input("yongzhongwen")[0].text, "用中文");
    }

    /// 简拼用的词，频次照雾凇词库。
    fn abbreviation_engine() -> Engine {
        engine(concat!(
            "an quan\t安全\t600165\nai qing\t爱情\t497323\nan\t按\t900000\na\t啊\t5366043\nai\t爱\t900000\n",
            "a a\t啊啊\t27365\nao ao\t嗷嗷\t10284\nan an\t暗暗\t12490\nai ren\t爱人\t134516\n",
            "ou er\t偶尔\t363095\no\t哦\t3563330\ne\t呃\t535105\ner shou che\t二手车\t797225\nou zhou\t欧洲\t507656\n",
            "zhu yi\t注意\t720563\nzhu yi an quan\t注意安全\t20614\nshi pin an quan\t食品安全\t90000\n",
            "na ge\t那个\t2349223\nneng gou\t能够\t671120\nnan guo\t难过\t300000\nng\t嗯\t20000\nneng\t能\t9000000\n",
            "hai mei\t还没\t500301\nhou mian\t后面\t489262\nhm\t噷\t0.9\nta\t他\t17596473\n",
            "ta\t她\t9000000\nta hao\t太好\t90\nai hao\t爱好\t300000\nhao ma\t好吗\t300000\n",
            "zen me ban\t怎么办\t375158\nzen me\t怎么\t2443644\nzai\t在\t19195987\nmo er ben\t墨尔本\t23568\n",
            "dian hua\t电话\t845015\ndian hua hao ma\t电话号码\t280917\nhao\t好\t9000000\nma\t吗\t9000000\n",
            "hui da\t回答\t798916\nhen da\t很大\t751716\nhen\t很\t3994436\nda\t打\t2882337\n",
            "ao si ka\t奥斯卡\t44767\nan shi\t按时\t162226\n",
        ))
    }

    #[test]
    fn vowel_initials_are_abbreviations_too() {
        // 简拼以前只认声母：安全、偶尔、二手车、欧洲打首字母一个都没有
        let e = abbreviation_engine();
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        for (input, want) in [
            ("oe", "偶尔"),
            ("oz", "欧洲"),
            ("esc", "二手车"),
            ("ar", "爱人"),
            ("zyaq", "注意安全"),
            ("zhuyiaq", "注意安全"),
            ("spaq", "食品安全"),
        ] {
            assert_eq!(texts(input)[0], want, "{input}：{:?}", texts(input));
        }
        let aq = texts("aq");
        assert!(aq[..2].contains(&"安全".to_string()) && aq[..2].contains(&"爱情".to_string()), "{aq:?}");
        // 「啊」连着打就是「啊啊」，不是「嗷嗷」「暗暗」的首字母
        assert_eq!(texts("aa")[0], "啊啊", "{:?}", texts("aa"));
        // 开头、打全的照旧
        assert_eq!(texts("a")[0], "啊");
        assert_eq!(texts("o")[0], "哦");
        assert!(texts("zhuyia").iter().any(|t| t == "注意"));
        // 拼音提示还是打的字母，不把大写露出来
        assert_eq!(e.input("oe")[0].pinyin, "O E");
        assert_eq!(crate::preedit::segment_input("oe", "O E").as_deref(), Some("o'e"));
    }

    #[test]
    fn a_lone_vowel_initial_is_not_one_character() {
        // gudinged：e 当「而」的首字母，凑出「固定 | 而 | 的」，把照着打的「固定额度」挤下去。a、o、e 本身就是音节（啊、哦、呃），
        // 当首字母只在两个字以上的词里说得通（安全 aq、二手车 esc）
        let e = engine(concat!(
            "gu ding\t固定\t900000\ner\t而\t9000000\nde\t得\t3000000\nde\t的\t50000000\n",
            "e\t额\t400000\ne du\t额度\t300000\ner qie\t而且\t2000000\n",
        ));
        let lone = |raw: &str| -> Vec<String> {
            e.input(raw)
                .into_iter()
                .filter(|c| c.words.iter().any(|w| matches!(w.pinyin.as_str(), "A" | "O" | "E")))
                .map(|c| c.text)
                .collect()
        };
        assert!(lone("gudinged").is_empty(), "{:?}", lone("gudinged"));
        // 两个字以上的词照旧
        assert_eq!(e.input("eq")[0].text, "而且");
    }



    #[test]
    fn a_stitched_sentence_does_not_hide_the_english_word() {
        // aa：词库里有字母「A」（读 a），拼出来的整句「A | A」和英文词 AA 同字，英文词就没加进来；
        // 它自己是硬凑的整句，排序时又被去掉，两个都没了。候选上限和外壳一样，「A | A」才进得了候选
        let mut config = EngineConfig::default();
        config.max_candidates = 1000;
        let e = engine(concat!(
            "a a\t啊啊\t27365\nao ao\t嗷嗷\t10284\nan an\t暗暗\t12490\na\t啊\t5366043\n",
            "a\tA\t1\nai\t爱\t900000\nan\t按\t900000\n",
        ))
        .with_config(config);
        e.load_english_str("AA\n");
        let cands = e.input("aa");
        let english = cands.iter().take(9).any(|c| c.text == "AA" && c.features.coverage_score == 0.0);
        assert!(english, "{:?}", cands.iter().map(|c| (&c.text, &c.pinyin)).collect::<Vec<_>>());
    }

    #[test]
    fn a_fuzzy_guess_does_not_crowd_out_the_typed_sentence() {
        // 纠错关着时 wencang 第一个是模糊音兜底的「文昌」（c 当 ch），照着打的「文 | 藏」以前因为和它只差最后一个字被去掉，
        // 纠错开着时它又排第一：开关纠错，第一名和句首词都对不上
        let mut e = engine(concat!(
            "wen chang\t文昌\t2000000\nwen can\t文灿\t2210\nwen\t文\t900000\ncang\t藏\t3000\n",
            "can\t参\t300000\ncan guan\t参观\t200000\n",
        ));
        e.set_typo_correction(false);
        let cands = e.input("wencang");
        assert!(cands[0].features.fuzzy, "{:?}", cands.iter().map(|c| &c.text).collect::<Vec<_>>());
        assert!(cands.iter().any(|c| c.text == "文藏"), "{:?}", cands.iter().map(|c| &c.text).collect::<Vec<_>>());
    }

    #[test]
    fn a_completion_does_not_crowd_out_the_typed_sentence() {
        // xiangqingjia：jia 补成 jiao 的「想请教」排在前面，打全了的「想 | 请假」以前因为和它只差最后一个字被去掉，
        // 前三个成了「详情见」「想请教」「像请假」。补全和纠错一样只能「加」候选
        let e = engine(concat!(
            "xiang qing jiao\t想请教\t500000\nxiang\t想\t900000\nxiang\t像\t300000\n",
            "qing jia\t请假\t3000\nqing\t请\t500000\njia\t假\t200000\n",
        ));
        let cands = e.input("xiangqingjia");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        let completion = cands.iter().position(|c| c.text == "想请教" && c.features.prefix_completion > 0.0);
        let typed = cands.iter().position(|c| c.text == "想请假" && c.features.prefix_completion == 0.0);
        assert!(completion.is_some_and(|c| typed.is_some_and(|t| c < t)), "{texts:?}");
    }

    #[test]
    fn a_completion_sentence_does_not_take_the_only_slot() {
        // ceha 两个音节只有一个整句名额：补成 cehao 的「测 | 好」分高，以前占了这个名额，照着打的「测 | 哈」整个没了
        let e = engine("ce\t测\t500000\nha\t哈\t2000\nhao\t好\t900000\n");
        let cands = e.input("ceha");
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        assert!(cands.iter().any(|c| c.text == "测好" && c.features.prefix_completion > 0.0), "{texts:?}");
        assert!(cands.iter().any(|c| c.text == "测哈" && c.features.prefix_completion == 0.0), "{texts:?}");
    }

    #[test]
    fn picking_a_vowel_abbreviation_teaches_no_wrong_reading() {
        // o、e 也是打全了的「哦」「呃」：选几次 oe 的「偶尔」，不能按 o e 这个读音收进用户词库
        let e = abbreviation_engine();
        for at in 0..6 {
            let top = e.input_at("oe", at).remove(0);
            assert_eq!(top.text, "偶尔");
            e.record_selection_with_pinyin_at(&top.text, Some(&top.pinyin), at);
        }
        assert!(e.user_words().is_empty(), "{:?}", e.user_words());
        assert_eq!(e.history_count("偶尔"), 6);
        assert_eq!(e.input_at("ouer", 10)[0].text, "偶尔");
    }

    #[test]
    fn syllables_without_a_vowel_do_not_block_abbreviations() {
        // ng、hm 是合法的音节（嗯、噷），可打的多半是两个声母：以前算「打全了」，后面的简拼都不试
        let e = abbreviation_engine();
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let ng = texts("ng");
        assert_eq!(&ng[..2], ["那个", "嗯"], "谁常用谁在前，「嗯」不被一串简拼挤没：{ng:?}");
        assert!(ng.iter().any(|t| t == "能够"), "{ng:?}");
        assert_eq!(texts("hm")[0], "还没", "{:?}", texts("hm"));
        assert!(texts("hm").iter().any(|t| t == "后面"), "{:?}", texts("hm"));
        assert_eq!(texts("dianhuahm")[0], "电话号码", "{:?}", texts("dianhuahm"));
        // ta 打全了：h、m 是后面两个字的声母（他还没），hm 不是一个音节
        let tahm = e.input("tahm");
        assert_eq!(tahm[0].pinyin, "ta h m", "{tahm:?}");
        assert!(tahm[..3].iter().any(|c| c.text == "他还没"), "{tahm:?}");
        // 打全的 neng 照旧
        assert_eq!(texts("neng")[0], "能");
    }

    #[test]
    fn a_syllable_typed_in_full_is_not_split_into_initials() {
        // 有一个字打全、别的打声母：me 是「么」，不是「墨尔」；hda 先出「回答」
        let e = abbreviation_engine();
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(texts("zmeb")[0], "怎么办", "{:?}", texts("zmeb"));
        let hda = texts("hda");
        assert_eq!(&hda[..2], ["回答", "很大"], "{hda:?}");
    }

    #[test]
    fn a_common_phrase_by_initials_is_not_taken_for_a_stitched_sentence() {
        // nanrd：「男人 | 的」比整词「男人的」分高，以前当成拼出来的整句：和排第一的「男人都」只差最后一个字，去掉了；
        // 三个音节的整词又按「读音这么长还能对上」压过它。最常用的「男人的」一个都没有
        let e = engine(concat!(
            "nan ren\t男人\t900000\nde\t的\t50000000\ndou\t都\t9000000\n",
            "nan ren de\t男人的\t34936\nnan ren dou\t男人都\t4886\nnan ren duo\t男人多\t3000\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let nanrd = texts("nanrd");
        assert_eq!(nanrd[0], "男人的", "{nanrd:?}");
        assert!(nanrd.iter().any(|t| t == "男人都"), "{nanrd:?}");
        // 打全了的照旧：拼出来的整句让给整词
        assert_eq!(texts("nanrendou")[0], "男人都");
    }

    #[test]
    fn a_common_word_typed_in_full_is_not_taken_for_a_stitched_sentence() {
        // fase：单字常用，「发 | 色」比整词「发色」分高，按字去重留下的是拼的这条。以前当它是硬凑的整句：让到更少见的
        // 「发涩」后面，又因为和「发涩」只差最后一个字被去掉，补回来只能排在最后
        let e = engine(concat!(
            "fa\t发\t9000000\nfa\t法\t8000000\nse\t色\t9000000\nse\t涩\t900\n",
            "fa se\t发色\t5652\nfa se\t发涩\t2125\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let fase = texts("fase");
        assert_eq!(&fase[..2], ["发色", "发涩"], "{fase:?}");
        // shenmede：拼出来的「什么 | 的」（词库里的「什么的」99999）是第一个，同音词「什么德」（100）以前按
        // 「三个音节的词排在读音一样的拼凑整句前面」插到了它前头
        let e = engine(concat!(
            "shen me\t什么\t9000000\nde\t的\t50000000\nde\t德\t900000\nde\t得\t9000000\n",
            "shen me de\t什么的\t99999\nshen me de\t什么德\t100\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        let shenmede = texts("shenmede");
        assert_eq!(shenmede[0], "什么的", "{shenmede:?}");
        assert!(shenmede.iter().any(|t| t == "什么德"), "{shenmede:?}");
        // 第一名是拼出来的常用词（比 | 亚）时，纠错的「不要」放在打全了的「比呀」后面，不提到第二压在它前面
        let e = engine(concat!(
            "bi\t比\t300000\nya\t亚\t300000\nbu\t不\t9000000\n",
            "bi ya\t比亚\t2630\nbi ya\t比呀\t1111\nbu yao\t不要\t2742644\nbi yao\t必要\t501776\n",
        ));
        let biya = e.input("biya");
        let at = |word: &str| biya.iter().position(|c| c.text == word);
        assert_eq!(biya[0].text, "比亚", "{biya:?}");
        assert!(at("不要").is_none_or(|i| Some(i) > at("比呀")), "{biya:?}");
        // 拼出来的不是词库里的词（是 | 但），照旧让给打全了的整词
        let e = engine("shi\t是\t90000000\ndan\t但\t9000000\nshi dan\t实弹\t3175\n");
        assert_eq!(e.input("shidan")[0].text, "实弹");
    }

    #[test]
    fn initials_swallowed_by_full_pinyin_still_find_the_word() {
        // 前面打全、最后两个字只打首字母，全拼换个切法就把这两个字母吞了，这个词以前整个出不来：
        // xinxiaq 读成 xin xia q（新 | 下去），shejifa 读成 she ji fa（设计法），bangy 读成 bang y
        let e = engine(concat!(
            "xin\t新\t3000000\nxin\t心\t2000000\nxia qu\t下去\t43938\n",
            "xin xi\t信息\t2000000\nan quan\t安全\t600165\nxin xi an quan\t信息安全\t100205\n",
            "she ji\t设计\t1500000\nfa\t发\t3000000\nfa\t法\t2000000\nshe ji fa\t设计法\t2180\n",
            "fang an\t方案\t500000\nshe ji fang an\t设计方案\t68550\n",
            "bang\t帮\t900000\nyi\t一\t9000000\nbang yang\t榜样\t97127\nban ge yue\t半个月\t61785\n",
            "shang\t上\t20000000\nde\t的\t50000000\nshang di\t上帝\t420196\nshang de\t上的\t502252\n",
            "shan guang deng\t闪光灯\t70302\n",
            "wo\t我\t30000000\nwo de\t我的\t502376\ndi er\t第二\t900000\nwo de er\t我的儿\t3333\n",
        ));
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        // 分数和照着打的第一名差不多、又比它常用：排在它后面（第二），第一名不动
        let xinxiaq = texts("xinxiaq");
        assert_eq!(&xinxiaq[..2], ["新下去", "信息安全"], "{xinxiaq:?}");
        // 差得多的（测试用的语言模型只看词频，简拼的罚分显得重）也在候选里，第一名不动
        let shejifa = texts("shejifa");
        assert_eq!(shejifa[0], "设计法", "{shejifa:?}");
        assert!(shejifa.iter().any(|t| t == "设计方案"), "{shejifa:?}");
        let bangy = texts("bangy");
        assert!(bangy.iter().skip(1).any(|t| t == "半个月"), "{bangy:?}");
        // 照着打的第一名本身就是常用词（没打完的「上帝」「上的」、打全了的「我的」）：只加在后面，前面的先后不变
        let shangd = texts("shangd");
        let at = |list: &[String], word: &str| list.iter().position(|t| t == word);
        assert!(at(&shangd, "闪光灯") > at(&shangd, "上的"), "{shangd:?}");
        assert!(at(&shangd, "闪光灯") > at(&shangd, "上帝"), "{shangd:?}");
        let wode = texts("wode");
        assert_eq!(wode[0], "我的", "{wode:?}");
        assert!(wode.iter().position(|t| t == "我的儿").is_none_or(|i| i > 1), "{wode:?}");
        // 后面三个字母都是首字母（shi p a q）、全拼读不通的（biao z d a：z 单独不是音节，主搜索的混合图里
        // d 后面的 a 只读成 da）也找得到，第一名不动
        let more = engine(concat!(
            "shi\t是\t9000000\npa\t怕\t500000\nqu\t去\t3000000\nshi pin an quan\t食品安全\t179120\n",
            "biao zhun\t标准\t800000\nda\t大\t3000000\nbiao zhun da an\t标准答案\t75000\n",
        ));
        for (raw, word) in [("shipaq", "食品安全"), ("biaozda", "标准答案")] {
            let list = more.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
            assert!(list.iter().skip(1).any(|t| t == word), "{raw}：{list:?}");
        }
        // 关了简拼不试
        let mut off = engine(concat!(
            "xin\t新\t3000000\nxia qu\t下去\t439383\nxin xi an quan\t信息安全\t100205\n",
        ));
        off.set_jianpin_fallback(false);
        assert!(!off.input("xinxiaq").iter().any(|c| c.text == "信息安全"));
    }

    #[test]
    fn far_tail_words_go_after_commoner_candidates_and_stay_in_the_list() {
        // 差得多的「最后几个字母当首字母」的词放在第一页后面、比它常用的整串候选后面，几个之间常用的在前；
        // 候选快满了也留在候选里，放不下几个时留常用的
        let word = |text: &str, freq: f64| {
            let mut c = ranked(text, "bao zh", 0.0, 5);
            c.words[0].freq = freq;
            c
        };
        let typed: Vec<Candidate> =
            (0..12).map(|i| word(&format!("词{i}"), if i == 10 { 5000.0 } else { 100.0 })).collect();
        let tail = || TailInitials {
            near: Vec::new(),
            far: vec![word("甲", 3000.0), word("乙", 2000.0), word("丙", 1000.0)],
        };
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();

        let mut list = typed.clone();
        add_tail_initials(&mut list, tail(), 5, 50);
        let got = texts(&list);
        assert_eq!(&got[9..15], ["词9", "词10", "甲", "乙", "丙", "词11"], "{got:?}");

        let mut full = typed.clone();
        add_tail_initials(&mut full, tail(), 5, 10);
        let got = texts(&full);
        assert_eq!(got.len(), 10, "{got:?}");
        assert_eq!(got[9], "甲", "{got:?}");
        assert_eq!(&got[..9], &texts(&typed)[..9], "{got:?}");
    }

    #[test]
    fn the_long_tail_keeps_words_from_every_abbreviation_tried() {
        // kda 既当三个首字母（看答案）也当 k + da（科大）搜。翻页长尾以前只查后一种：束搜索没留下的「看答案」就选不到了
        // 每个位置只留一个词，「看答案」进不了束搜索
        let mut config = EngineConfig::default();
        config.beam.max_expansions_per_state = 1;
        let e = engine(concat!(
            "ke da\t科大\t800000\nkan da an\t看答案\t7231\nke da an\t科大安\t90000\n",
            "kan\t看\t900000\nda\t大\t900000\nan\t按\t900000\n",
        ))
        .with_config(config);
        let kda = e.input("kda");
        assert!(kda.iter().any(|c| c.text == "看答案"), "{:?}", kda.iter().map(|c| &c.text).collect::<Vec<_>>());
    }

    #[test]
    fn english_words_stay_ahead_of_vowel_abbreviations() {
        // 英文词十个有九个带元音，凑出「奥斯卡」也多半是英文；两个字母又是常用词的（as 按时）中文在前
        let e = abbreviation_engine();
        e.load_english_str("ask\nas\n");
        let texts = |raw: &str| e.input(raw).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(&texts("ask")[..2], ["ask", "奥斯卡"], "{:?}", texts("ask"));
        assert_eq!(&texts("as")[..2], ["按时", "as"], "{:?}", texts("as"));
    }

    #[test]
    fn stretched_mixed_parse_does_not_bury_raw_input() {
        // 没有英文词表时，Hello 被混简拼凑成「合理了哦」，原样输入不能垫底
        let e = engine(concat!(
            "he li\t合理\t50000\n",
            "le o\t了哦\t30000\n",
            "ke yi\t可以\t50000\n",
        ));
        assert_eq!(e.input("Hello")[0].text, "Hello");
        // 省略在词里面的照旧
        assert_eq!(e.input("kyi")[0].text, "可以");
    }

    #[test]
    fn erhua() {
        let e = default_engine();
        let cands = e.input("huar");
        assert!(cands.iter().any(|c| c.text == "花儿"), "{:?}", cands);
    }

    #[test]
    fn empty_input() {
        let e = default_engine();
        assert!(e.input("").is_empty());
        assert!(e.input("   ").is_empty());
    }

    #[test]
    fn unknown_input_falls_back_to_pinyin() {
        let e = engine("");
        let cands = e.input("xian");
        assert!(!cands.is_empty());
        assert_eq!(cands[0].text, "xian");
    }

    fn beam_path(words: &[(&str, &str, usize, usize, bool)]) -> BeamPath {
        // (字, 拼音, 只打了声母的音节数, 纠错数, 词库认识)
        let words: Vec<BeamWord> = words
            .iter()
            .map(|&(text, pinyin, abbrev, typos, known)| BeamWord {
                text: text.into(),
                pinyin: pinyin.into(),
                freq: 1.0,
                known,
                syllable_count: pinyin.split_whitespace().count(),
                jianpin: abbrev > 0,
                abbrev,
                ends_abbrev: false,
                typos,
                swaps: 0,
                completion: 0,
                start: 0,
                end: 0,
            })
            .collect();
        BeamPath {
            text: words.iter().map(|w| w.text.as_str()).collect(),
            pinyin: words.iter().map(|w| w.pinyin.as_str()).collect::<Vec<_>>().join(" "),
            words,
            score: 0.0,
            lm_score: 0.0,
            lexical_cost: 0.0,
            coverage: 1.0,
            word_freq: None,
            jianpin: false,
            typos: 0,
            completion: 0,
        }
    }

    #[test]
    fn nnlm_skips_garbage_paths() {
        // sdsjdsds：每个字母都只是声母，凑出来的整句不值得让模型重排（#227）
        let garbage = beam_path(&[
            ("说的", "s d", 2, 0, true),
            ("是", "s", 1, 0, true),
            ("假的", "j d", 2, 0, true),
            ("山东省", "s d s", 3, 0, true),
        ]);
        assert_eq!(weak_syllables(&garbage), 8);
        // 打全的长句，最后一个音节只打了声母、中间纠了一处错：照样重排
        let sentence = beam_path(&[
            ("我想", "wo xiang", 0, 0, true),
            ("去", "qu", 0, 0, true),
            ("字节", "zi jie", 0, 1, true),
            ("上班", "shang b", 1, 0, true),
        ]);
        assert_eq!(weak_syllables(&sentence), 3);
        assert!(weak_syllables(&sentence) * 2 <= 7);
        // 词库不认识的段整段算
        let raw = beam_path(&[("qwer", "q w e r", 0, 0, false), ("你", "ni", 0, 0, true)]);
        assert_eq!(weak_syllables(&raw), 4);
    }

    #[test]
    fn typed_reading_is_what_the_letters_say() {
        // 每个音节都打全了、词库里都有：照着读的，没纠错
        let typed = beam_path(&[("测", "ce", 0, 0, true), ("好", "hao", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&typed), Some(0));
        // c 当成按错的 d：也是「照着读」的形状，但纠了一处
        let mut corrected = beam_path(&[("的", "de", 0, 1, true), ("好", "hao", 0, 0, true)]);
        corrected.typos = 1;
        assert_eq!(typed_reading_typos(&corrected), Some(1));
        // 中间夹着只打了声母的音节（zh r ge）、词库不认识的段：不算
        let abbrev = beam_path(&[("主人", "zh r", 2, 0, true), ("个", "ge", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&abbrev), None);
        let raw = beam_path(&[("qw", "q w", 0, 0, false), ("你", "ni", 0, 0, true)]);
        assert_eq!(typed_reading_typos(&raw), None);
        // 最后一个音节还没打完（ce hao h）：算
        let mut tail = beam_path(&[("测", "ce", 0, 0, true), ("好好", "hao h", 1, 0, true)]);
        tail.words[1].ends_abbrev = true;
        assert_eq!(typed_reading_typos(&tail), Some(0));
    }

    #[test]
    fn corrected_candidates_never_outrank_the_typed_reading() {
        let cand = |text: &str, pinyin: &str, score: f64, typos: f32| Candidate {
            text: text.into(),
            pinyin: pinyin.into(),
            score,
            features: Feature {
                typo_count: typos,
                typo: if typos > 0.0 { 1.0 } else { 0.0 },
                ..Feature::default()
            },
            words: Vec::new(),
            consumed: 0,
        };
        // cehao：纠错出来的「的好」分数高得多（词频、神经语言模型），也只能排在「测好」后面
        let mut list = vec![
            cand("的好", "de hao", -18.0, 1.0),
            cand("测好", "ce hao", -30.0, 0.0),
            cand("得好", "de hao", -32.0, 1.0),
        ];
        typed_reading_first(&mut list, &[Some(1), Some(0), Some(1)]);
        assert!(list[0].score < list[1].score, "{:?}", list[0].score);
        assert_eq!(list[1].score, -30.0);
        assert_eq!(list[2].score, -32.0, "本来就在后面的不动");

        // jintiam：照字母读要四个音节（jin ti a m），纠一处的「今天」两个音节就读完了，不压
        let mut list = vec![
            cand("今天", "jin tian", -17.0, 1.0),
            cand("金提阿玛", "jin ti a m", -50.0, 0.0),
        ];
        typed_reading_first(&mut list, &[Some(1), Some(0)]);
        assert_eq!(list[0].score, -17.0);

        // cehaohoi：纠一处就读得通（测好后），纠两处的（的好后）不能排到它前面
        let mut list = vec![
            cand("的好后", "de hao hou", -20.0, 2.0),
            cand("测好后", "ce hao hou", -35.0, 1.0),
        ];
        typed_reading_first(&mut list, &[Some(2), Some(1)]);
        assert!(list[0].score < list[1].score);

        // 没有照着读的读法（shijain、zhrge）：纠错的照常排第一
        let mut list = vec![cand("时间", "shi jian", -10.0, 1.0)];
        typed_reading_first(&mut list, &[None]);
        assert_eq!(list[0].score, -10.0);
    }

    #[test]
    fn typed_syllables_win_over_a_frequent_neighbour_key() {
        // d 就在 c 上面：「的」「得好」的词频比「测」高几个数量级，打的是 ce 就该出 ce 的字
        let e = engine(concat!(
            "de\t的\t90000000\n",
            "de\t得\t9000000\n",
            "de hao\t得好\t800000\n",
            "ce\t测\t20000\n",
            "ce\t侧\t15000\n",
            "hao\t好\t5000000\n",
            "hou\t后\t4000000\n",
        ));
        e.set_context("我本地");
        for (input, want) in [("cehao", "测好"), ("cehaohou", "测好后")] {
            let texts: Vec<String> = e.input(input).into_iter().map(|c| c.text).collect();
            assert_eq!(texts[0], want, "{input}: {texts:?}");
            // 按的那个音节的单字都要选得到
            for single in ["测", "侧"] {
                assert!(texts.iter().any(|t| t == single), "{input} 没有「{single}」：{texts:?}");
            }
        }
    }

    fn ranked(text: &str, pinyin: &str, typos: f32, consumed: usize) -> Candidate {
        Candidate {
            text: text.into(),
            pinyin: pinyin.into(),
            score: 0.0,
            features: Feature {
                typo_count: typos,
                typo: if typos > 0.0 { 1.0 } else { 0.0 },
                coverage_score: 1.0,
                ..Feature::default()
            },
            words: vec![CandidateWord {
                text: text.into(),
                pinyin: pinyin.into(),
                freq: 1000.0,
                known: true,
            }],
            consumed,
        }
    }

    #[test]
    fn corrections_have_a_quota_when_the_input_reads_as_typed() {
        // nishi：照着打读得通，第一名是「你是」。纠错出来的整词以前成片接在句首单字后面，
        // ni 剩下的单字被压到好几页以后。只留最前面的 TYPO_QUOTA 个，其余挪到最后
        let mut list = vec![
            ranked("你是", "ni shi", 0.0, 5),
            ranked("你", "ni", 0.0, 2),
            ranked("即使", "ji shi", 1.0, 5),
            ranked("笔试", "bi shi", 1.0, 5),
            ranked("及时", "ji shi", 1.0, 5),
            ranked("迷失", "mi shi", 1.0, 5),
            ranked("技师", "ji shi", 1.0, 5),
            ranked("倪", "ni", 0.0, 2),
            ranked("霓", "ni", 0.0, 2),
        ];
        settle_corrections(&mut list, 5);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts,
            ["你是", "你", "即使", "笔试", "及时", "倪", "霓", "迷失", "技师"],
            "只留 {TYPO_QUOTA} 个纠错候选在原位，其余到最后，先后不变"
        );
        assert!(
            list.windows(2).all(|w| w[0].score > w[1].score),
            "分数跟着顺序递减"
        );

        // 名额以内的不动
        let mut list = vec![
            ranked("今天", "jin tian", 0.0, 7),
            ranked("见天", "jian tian", 1.0, 7),
            ranked("今", "jin", 0.0, 3),
        ];
        settle_corrections(&mut list, 7);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["今天", "见天", "今"]);

        // 简拼排第一也算读得通（mhw 的「美猴王」）：纠错的照样有名额
        let mut list = vec![ranked("美猴王", "m h w", 0.0, 3)];
        list[0].features.full_jianpin = 1.0;
        for word in ["木屋", "木纹", "目无", "牧文", "木碗"] {
            list.push(ranked(word, "mu wu", 1.0, 3));
        }
        list.push(ranked("没", "m", 0.0, 1));
        settle_corrections(&mut list, 3);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["美猴王", "木屋", "木纹", "目无", "没", "牧文", "木碗"]);
    }

    #[test]
    fn corrections_are_not_capped_when_the_top_is_a_correction() {
        // jintiam：纠一处的「今天」两个音节就读完了，照着打要四个音节（金提阿玛）。这串字母多半就是按错了，
        // 纠错的是正经候选：不让位，也不限名额
        let mut list = vec![
            ranked("今天", "jin tian", 1.0, 7),
            ranked("金提阿玛", "jin ti a ma", 0.0, 7),
            ranked("今", "jin", 0.0, 3),
            ranked("今日", "jin ri", 1.0, 5),
            ranked("简体", "jian ti", 1.0, 5),
            ranked("金田", "jin tian", 1.0, 7),
            ranked("进", "jin", 0.0, 3),
        ];
        let before: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        settle_corrections(&mut list, 7);
        let after: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        assert_eq!(after, before);

        // zhognguo：没有照着打的读法，同样不动
        let mut list = vec![
            ranked("中国", "zhong guo", 1.0, 8),
            ranked("钟国", "zhong guo", 1.0, 8),
            ranked("种过", "zhong guo", 1.0, 8),
            ranked("重过", "zhong guo", 1.0, 8),
            ranked("中", "zh", 0.0, 2),
        ];
        let before: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        settle_corrections(&mut list, 8);
        let after: Vec<String> = list.iter().map(|c| c.text.clone()).collect();
        assert_eq!(after, before);
    }

    #[test]
    fn the_last_step_puts_a_correction_behind_the_typed_reading() {
        // 不管前面哪一步把纠错的挪到了第一个，最后一步都把它放回照着打的读法后面（音节不比它少时）
        let mut list = vec![
            ranked("谁还要", "shei hai yao", 1.0, 9),
            ranked("谁嗨哟", "shei hai yo", 0.0, 9),
            ranked("谁", "shei", 0.0, 4),
        ];
        settle_corrections(&mut list, 9);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["谁嗨哟", "谁还要", "谁"]);

        // 名额先给用户选过的
        let mut list = vec![
            ranked("你是", "ni shi", 0.0, 5),
            ranked("即使", "ji shi", 1.0, 5),
            ranked("笔试", "bi shi", 1.0, 5),
            ranked("及时", "ji shi", 1.0, 5),
            ranked("迷失", "mi shi", 1.0, 5),
            ranked("技师", "ji shi", 1.0, 5),
            ranked("你", "ni", 0.0, 2),
        ];
        list[4].features.history_use_count = 2.0;
        settle_corrections(&mut list, 5);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["你是", "即使", "笔试", "迷失", "你", "及时", "技师"]);

        // 选过的再多，留在原位的也只有三个（选得最多的）：ming 里的「经、惊、竟、静」
        let mut list = vec![ranked("明", "ming", 0.0, 4)];
        for (word, heat) in [("经", 9.0), ("惊", 1.0), ("竟", 5.0), ("静", 3.0), ("径", 0.0)] {
            let mut c = ranked(word, "jing", 1.0, 4);
            c.features.history_use_count = heat;
            list.push(c);
        }
        list.push(ranked("铭", "ming", 0.0, 4));
        settle_corrections(&mut list, 4);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["明", "经", "竟", "静", "铭", "惊", "径"]);
    }

    #[test]
    fn typos_never_end_up_ahead_of_the_typed_reading() {
        // sheihaiyo：前面的步骤把补全的整句挪走以后，纠错的「谁还要」又到了第一个
        let mut list = vec![
            ranked("谁还要", "shei hai yao", 1.0, 9),
            ranked("谁嗨哟", "shei hai yo", 0.0, 9),
            ranked("谁还有", "shei hai you", 0.0, 9),
        ];
        typos_after_typed(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["谁嗨哟", "谁还要", "谁还有"]);
        assert!(
            list.windows(2).all(|w| w[0].score > w[1].score),
            "分数跟着顺序递减"
        );

        // 纠错以后音节更少（jintiam -> 今天）：不挪
        let mut list = vec![
            ranked("今天", "jin tian", 1.0, 7),
            ranked("金蹄啊", "jin ti a", 0.0, 7),
        ];
        typos_after_typed(&mut list);
        assert_eq!(list[0].text, "今天");
    }

    #[test]
    fn prefix_words_follow_the_typed_syllables_when_the_top_is_a_correction() {
        // yusezhi：第一名「越职」是删掉 s 纠出来的（yue zhi），按它对齐的话 yu、yu se 一个边界都对不上，
        // 句首词（语塞、雨）全被筛掉，以前一共只剩 6 个候选
        let result = vec![
            ranked("越职", "yue zhi", 1.0, 7),
            ranked("雨色质", "yu se zhi", 0.0, 7),
        ];
        let mut prefix = vec![
            ranked("语塞", "yu se", 0.0, 4),
            ranked("雨", "yu", 0.0, 2),
            ranked("越", "yue", 1.0, 3),
        ];
        prefix_on_syllable_boundaries(&result, "yusezhi", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert!(
            texts.contains(&"语塞") && texts.contains(&"雨"),
            "{texts:?}"
        );

        // gaj：第一名「感」是单音节的纠错词，以前一个句首词都不留（ga 的单字没了）
        let result = vec![ranked("感", "gan", 1.0, 3), ranked("噶举", "ga ju", 0.0, 3)];
        let mut prefix = vec![ranked("嘎", "ga", 0.0, 2)];
        prefix_on_syllable_boundaries(&result, "gaj", &mut prefix);
        assert_eq!(prefix.len(), 1);
    }

    #[test]
    fn typed_reading_of_a_char_survives_a_cheaper_correction() {
        // 蹲：dun 常用、cun 冷门。纠错把 c 读成 d 得到的「蹲」便宜得多，以前同一个跨度里按代价去重，
        // 照着打的 cun 被去掉，纠错的又因为第一名没纠错被筛掉，cunzai 里一个「蹲」都没有
        let e = engine(concat!(
            "cun zai\t存在\t500000\n",
            "cun\t存\t90000\n",
            "cun\t村\t80000\n",
            "dun\t蹲\t66158\n",
            "cun\t蹲\t1\n",
            "zai\t在\t900000\n",
        ));
        let found = e.input("cunzai");
        assert_eq!(found[0].text, "存在");
        assert!(
            found.iter().any(|c| c.text == "蹲" && c.pinyin == "cun"),
            "{:?}",
            found.iter().map(|c| (&c.text, &c.pinyin)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn completions_go_after_every_exact_word() {
        // fangxiangji：「放像机」已经第一，补全的「方向键」（jian）也不能压在打全了的「芳香剂」前面
        let mut completion = ranked("方向键", "fang xiang jian", 0.0, 11);
        completion.features.prefix_completion = 1.0;
        let mut list = vec![
            ranked("放像机", "fang xiang ji", 0.0, 11),
            completion,
            ranked("芳香剂", "fang xiang ji", 0.0, 11),
        ];
        completions_after_exact_words(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["放像机", "芳香剂", "方向键"]);
    }

    #[test]
    fn completions_go_after_an_exact_word_found_as_a_composition() {
        // taita：分最高的切法是「太 | 他」，字连起来就是词库里的「太他」，补全的「太太」（tai）也得排在它后面
        let mut completion = ranked("太太", "tai tai", 0.0, 5);
        completion.features.prefix_completion = 1.0;
        let mut composed = ranked("太他", "tai ta", 0.0, 5);
        composed.words = ["太", "他"]
            .iter()
            .zip(["tai", "ta"])
            .map(|(text, pinyin)| CandidateWord {
                text: (*text).into(),
                pinyin: pinyin.into(),
                freq: 900000.0,
                known: true,
            })
            .collect();
        composed.features.word_freq = Some(2000.0);
        let mut list = vec![completion, composed];
        completions_after_exact_words(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["太他", "太太"]);
    }

    /// 用几个词拼出来的整句（打全了、没纠错），`word_freq` 是字连起来在词库里的词频。
    fn stitched(words: &[(&str, &str)], word_freq: Option<f64>, score: f64) -> Candidate {
        let text: String = words.iter().map(|(t, _)| *t).collect();
        let pinyin = words.iter().map(|(_, p)| *p).collect::<Vec<_>>().join(" ");
        let consumed = pinyin.replace(' ', "").len();
        let mut c = ranked(&text, &pinyin, 0.0, consumed);
        c.words = words
            .iter()
            .map(|(t, p)| CandidateWord { text: (*t).into(), pinyin: (*p).into(), freq: 900000.0, known: true })
            .collect();
        c.features.word_freq = word_freq;
        c.score = score;
        c
    }

    #[test]
    fn a_long_word_found_as_a_composition_goes_before_stitched_sentences() {
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        // womenyidao：束搜索把「我们一到」（万象 140）拼成了「我们 | 一 | 到」，以前长词只认单个整词，它按分数排在
        // 读音一样、硬凑的「我们 | 移 | 到」后面（和别的整句只差最后一个字时反倒排第一：被去掉、再当同音词补回来）
        let mut list = vec![
            stitched(&[("我们", "wo men"), ("移", "yi"), ("到", "dao")], None, -10.0),
            stitched(&[("我们", "wo men"), ("一", "yi"), ("到", "dao")], Some(140.0), -11.0),
        ];
        protect_exact_input(&mut list);
        assert_eq!(texts(&list), ["我们一到", "我们移到"]);
        // 有单个的长词时照旧只认单个的：拼出来的「同自己」（680）不挡在「童子鸡」（756）前面
        let mut word = ranked("童子鸡", "tong zi ji", 0.0, 8);
        word.words[0].freq = 756.0;
        word.score = -12.0;
        let mut list = vec![stitched(&[("同", "tong"), ("自己", "zi ji")], Some(680.0), -10.0), word];
        protect_exact_input(&mut list);
        assert_eq!(texts(&list), ["童子鸡", "同自己"]);
        // 只打了首字母的不算（busf 的「不 | 守法」）
        let mut abbreviated = stitched(&[("我们", "wo men"), ("一", "yi"), ("到", "dao")], Some(140.0), -11.0);
        abbreviated.features.full_jianpin = 1.0;
        let mut list = vec![stitched(&[("我们", "wo men"), ("移", "yi"), ("到", "dao")], None, -10.0), abbreviated];
        protect_exact_input(&mut list);
        assert_eq!(texts(&list), ["我们移到", "我们一到"]);
    }

    #[test]
    fn a_long_sentence_keeps_one_variant_of_its_last_character() {
        // zhoumopashanba：最后一个字最没把握（句末的语气词），「爬山把」排第一时「爬山吧」也得在。
        // 以前只差最后一个字的一条不留，名额给了开头就不一样的「咒魔爬山把」
        let words = |head: (&'static str, &'static str), last: &'static str| {
            [head, ("爬山", "pa shan"), (last, "ba")]
        };
        // 开头不一样的几条和第一条差 3 分以上，不算分数接近的（CLOSE_SENTENCE_MARGIN），只有三个名额
        let mut list = vec![
            stitched(&words(("周末", "zhou mo"), "把"), None, -10.0),
            stitched(&words(("周末", "zhou mo"), "吧"), None, -10.5),
            stitched(&words(("咒魔", "zhou mo"), "把"), None, -14.0),
            stitched(&words(("周末", "zhou mo"), "爸"), None, -14.5),
            stitched(&words(("州墨", "zhou mo"), "把"), None, -15.0),
            stitched(&words(("皱眉", "zhou mo"), "把"), None, -15.5),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        // 只留一条；它不占整句名额，开头不一样的照样留三条
        assert_eq!(texts, ["周末爬山把", "周末爬山吧", "咒魔爬山把", "州墨爬山把"]);
        // 差 3 分以上的不留：最后一个字没什么好犹豫的（带伞 / 带三）
        let mut list = vec![
            stitched(&words(("周末", "zhou mo"), "吧"), None, -10.0),
            stitched(&words(("周末", "zhou mo"), "爸"), None, -14.0),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["周末爬山吧"]);
        // 换成句末语气词的差得多也留：词级模型分不清句末的「吧 / 把」
        let mut list = vec![
            stitched(&words(("周末", "zhou mo"), "把"), None, -10.0),
            stitched(&words(("周末", "zhou mo"), "吧"), None, -14.0),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["周末爬山把", "周末爬山吧"]);
        // 最后一个音节是补全出来的差得多也留：jingjiteq 的 q 是 qu 还是 quan 本来就没定
        let completed = |last: &'static str, reading: &'static str, score: f64| {
            let mut c = stitched(&[("经济", "jing ji"), (last, reading)], None, score);
            c.features.prefix_completion = 1.0;
            c
        };
        let mut list = vec![completed("特权", "te quan", -10.0), completed("特区", "te qu", -15.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["经济特权", "经济特区"]);
        // 三个音节以内照旧一条不留：两三个字的「整句」多半是单字硬凑的
        let mut list = vec![
            stitched(&[("爬山", "pa shan"), ("把", "ba")], None, -10.0),
            stitched(&[("爬山", "pa shan"), ("吧", "ba")], None, -10.5),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["爬山把"]);
    }

    #[test]
    fn close_sentences_of_a_long_input_get_more_slots() {
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        let sentence = |head: &'static str, score: f64| {
            stitched(&[(head, "zhou mo"), ("爬山", "pa shan"), ("吧", "ba")], None, score)
        };
        // 五个音节：和第一条差 3 分以内的整句最多留 6 条（chepiaoshang…dibachexiang 的「第八车厢」只比「底把车厢」低 0.12）
        let mut list = vec![
            sentence("周末", -10.0),
            sentence("咒魔", -10.3),
            sentence("州墨", -10.6),
            sentence("皱眉", -10.9),
            sentence("骤没", -11.2),
            sentence("粥末", -11.5),
            sentence("轴模", -11.8),
            sentence("宙摩", -30.0),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(
            texts(&list),
            ["周末爬山吧", "咒魔爬山吧", "州墨爬山吧", "皱眉爬山吧", "骤没爬山吧", "粥末爬山吧"]
        );
        // 差得多的照旧只留 3 条
        let mut list = vec![
            sentence("周末", -10.0),
            sentence("咒魔", -14.0),
            sentence("州墨", -15.0),
            sentence("皱眉", -16.0),
        ];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["周末爬山吧", "咒魔爬山吧", "州墨爬山吧"]);
        // 三个音节照旧最多 2 条：短输入的「整句」多半是单字硬凑的
        let short = |head: &'static str, score: f64| stitched(&[(head, "pa"), ("山", "shan"), ("吧", "ba")], None, score);
        let mut list = vec![short("爬", -10.0), short("怕", -10.2), short("帕", -10.4)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["爬山吧", "怕山吧"]);
    }

    #[test]
    fn a_closer_tail_variant_replaces_a_far_sentence_in_place() {
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        let s = |a: &'static str, b: &'static str, score: f64| {
            stitched(&[("新同事", "xin tong shi"), (a, "ru zhi"), (b, "bao dao")], None, score)
        };
        // 「入职报到」只差最后一个字、低 7.4 分，被挡掉；留下的「乳汁报道」「如指报道」低 18、20 分。
        // 换掉分最低的「如指报道」，放在它的位置上，第一页条数不变
        let mut list = vec![s("入职", "报道", -51.7), s("入职", "报到", -59.1), s("乳汁", "报道", -69.7), s("如指", "报道", -71.5)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["新同事入职报道", "新同事乳汁报道", "新同事入职报到"]);
        // 留下的都比它分高，不换
        let mut list = vec![s("入职", "报道", -51.7), s("入职", "报到", -59.1), s("乳汁", "报道", -55.0), s("如指", "报道", -56.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["新同事入职报道", "新同事乳汁报道", "新同事如指报道"]);
        let zuowei = |last: &'static str, score: f64| stitched(&[("我们用", "wo men yong"), ("作为", "zuo wei"), (last, "tiao")], None, score);
        let weitiao = |score: f64| stitched(&[("我们用", "wo men yong"), ("做", "zuo"), ("微调", "wei tiao")], None, score);
        // 只高一点的不换：「作为跳」低 3.6 分被挡掉，只比「做微调」高 0.5（开头错了比最后一个字错了难改）
        let mut list = vec![zuowei("条", -41.9), zuowei("跳", -45.5), weitiao(-46.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["我们用作为条", "我们用做微调"]);
        // 已经多留了一条只差最后一个字的（「作为调」分数接近），不再换进第二条，哪怕「做微调」低得多
        let mut list = vec![zuowei("条", -41.9), zuowei("调", -43.5), zuowei("跳", -44.0), weitiao(-50.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["我们用作为条", "我们用作为调", "我们用做微调"]);
        // 切法不一样的不换：wokuaichila 的「我酷爱吃辣」（wo ku ai）分低，却是要的那条
        let kuai = |last: &'static str, score: f64| stitched(&[("我", "wo"), ("快吃", "kuai chi"), (last, "la")], None, score);
        let kuai_ai = stitched(&[("我", "wo"), ("酷爱", "ku ai"), ("吃辣", "chi la")], None, -20.0);
        let mut list = vec![kuai("啦", -10.0), kuai("辣", -14.0), kuai_ai];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["我快吃啦", "我酷爱吃辣"]);
        // 三个音节以内不换（只差最后一个字的本来就一条不留）
        let short = |a: &'static str, b: &'static str, score: f64| stitched(&[(a, "ru zhi"), (b, "le")], None, score);
        let mut list = vec![short("入职", "了", -10.0), short("入职", "乐", -17.0), short("乳汁", "了", -25.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["入职了", "乳汁了"]);
    }

    #[test]
    fn a_sentence_split_into_other_syllables_keeps_one_slot() {
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        let qie = |head: &'static str, score: f64| stitched(&[(head, "qie"), ("不", "bu"), ("会飞", "hui fei")], None, score);
        // qiebuhuifei：整句名额全给了「且、切、窃……不会飞」，只差头一个字；切成 qi e 的「企鹅不会飞」排第六，
        // 以前第一页没有，要它只能打 qi'e。切法不一样、分数差 8 以内的留一条，不占名额
        let penguin = stitched(&[("企鹅", "qi e"), ("不", "bu"), ("会飞", "hui fei")], None, -16.0);
        let mut list = vec![qie("且", -10.0), qie("切", -10.5), qie("窃", -14.0), qie("怯", -15.0), qie("妾", -15.5), penguin.clone()];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["且不会飞", "切不会飞", "窃不会飞", "企鹅不会飞"]);
        // 只留一条：再来一条 qi e 的「起饿不会飞」不留
        let other = stitched(&[("起", "qi"), ("饿", "e"), ("不", "bu"), ("会飞", "hui fei")], None, -16.5);
        let mut list = vec![qie("且", -10.0), qie("切", -10.5), qie("窃", -14.0), qie("怯", -15.0), penguin.clone(), other];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["且不会飞", "切不会飞", "窃不会飞", "企鹅不会飞"]);
        // 差得多的不留：多半是硬切出来的
        let mut far = penguin.clone();
        far.score = -18.5;
        let mut list = vec![qie("且", -10.0), qie("切", -10.5), qie("窃", -14.0), qie("怯", -15.0), far];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["且不会飞", "切不会飞", "窃不会飞"]);
        // 留下的整句里已经有另一种切法了，不再多留
        let mut list = vec![qie("且", -10.0), penguin.clone(), qie("切", -10.5), qie("窃", -14.0), qie("怯", -15.0)];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["且不会飞", "企鹅不会飞", "切不会飞"]);
        // 末音节补全出来的不算：切法不一样是因为补了字母，不是另一种读法
        let mut completed = penguin.clone();
        completed.features.prefix_completion = 1.0;
        let mut list = vec![qie("且", -10.0), qie("切", -10.5), qie("窃", -14.0), qie("怯", -15.0), completed];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["且不会飞", "切不会飞", "窃不会飞"]);
        // 留下的纠错、补全出来的整句拼音不一样，也不算已经有别的切法了：万象带模型打 kalideyuebuduole，
        // 留了把 yue 当成 ye 的「卡里的也不多了」，以前「卡里的余额不多了」（yu e）就一条都不留
        let yue = |head: &'static str, score: f64| stitched(&[("卡里的", "ka li de"), (head, "yue"), ("不多了", "bu duo le")], None, score);
        let mut typo = stitched(&[("卡里的", "ka li de"), ("也", "ye"), ("不多了", "bu duo le")], None, -11.0);
        typo.features.typo_count = 1.0;
        typo.features.typo = 1.0;
        let balance = stitched(&[("卡里的", "ka li de"), ("余额", "yu e"), ("不多了", "bu duo le")], None, -16.0);
        let mut list = vec![yue("月", -10.0), typo, yue("约", -13.5), yue("越", -14.0), yue("乐", -14.5), balance];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["卡里的月不多了", "卡里的约不多了", "卡里的越不多了", "卡里的余额不多了", "卡里的也不多了"]);
        // 雾凇打 wokuaichila，留了把 la 补成 lai、和第一条只差最后一个字的「我快吃来」，以前「我酷爱吃辣」（ku ai）也一条都不留
        let kuai = |head: &'static str, chi: &'static str, score: f64| stitched(&[("我", "wo"), (head, "kuai"), (chi, "chi"), ("啦", "la")], None, score);
        let mut lai = stitched(&[("我", "wo"), ("快", "kuai"), ("吃", "chi"), ("来", "lai")], None, -11.0);
        lai.features.prefix_completion = 1.0;
        let kuai_ai = stitched(&[("我", "wo"), ("酷爱", "ku ai"), ("吃辣", "chi la")], None, -16.0);
        let mut list = vec![kuai("快", "吃", -10.0), lai, kuai("快", "持", -13.5), kuai("块", "吃", -14.0), kuai("筷", "吃", -14.5), kuai_ai];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["我快吃啦", "我快吃来", "我快持啦", "我块吃啦", "我酷爱吃辣"]);
        // 三个音节以内不留：yuewen 换一种切法是硬凑的「与俄文」
        let yue = |head: &'static str, score: f64| stitched(&[(head, "yue"), ("文", "wen")], None, score);
        let split = stitched(&[("与", "yu"), ("俄", "e"), ("文", "wen")], None, -12.0);
        let mut list = vec![yue("越", -10.0), yue("月", -10.5), split];
        compose_candidates(&mut list, Vec::new(), 10);
        assert_eq!(texts(&list), ["越文"]);
    }

    #[test]
    fn an_exact_word_found_as_a_composition_anchors_when_no_other_word_does() {
        let composed = |text: &str, pinyin: &str, word_freq: Option<f64>| {
            let mut c = ranked(text, pinyin, 0.0, pinyin.len());
            c.words = text
                .chars()
                .zip(pinyin.split_whitespace())
                .map(|(ch, syllable)| CandidateWord {
                    text: ch.to_string(),
                    pinyin: syllable.into(),
                    freq: 900000.0,
                    known: true,
                })
                .collect();
            c.features.word_freq = word_freq;
            c
        };
        let texts = |list: &[Candidate]| list.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        // xinxia：「新 | 下」字连起来就是词库里的「新下」，硬凑的「心 | 下」、补全的「新鲜」都排在它后面
        let mut completion = ranked("新鲜", "xin xian", 0.0, 6);
        completion.features.prefix_completion = 1.0;
        let mut list = vec![
            completion,
            composed("心下", "xin xia", None),
            composed("新下", "xin xia", Some(2000.0)),
        ];
        protect_exact_input(&mut list);
        assert_eq!(texts(&list), ["新下", "新鲜", "心下"]);
        // 有别的实在的词时照旧拿它当锚点（zidao 的「自导」）：拼的「自 | 到」比它少见，让到它后面
        let mut word = ranked("自导", "zi dao", 0.0, 5);
        word.words[0].freq = 5000.0;
        let mut list = vec![composed("自到", "zi dao", Some(1500.0)), word];
        protect_exact_input(&mut list);
        assert_eq!(texts(&list), ["自导", "自到"]);
    }

    #[test]
    fn typed_prefixes_stay_when_the_top_is_a_correction() {
        // jitnian：第一名「今天」（jin tian）纠了一处，和字母一个音节边界都对不上；
        // 照着打的 ji 的字以前全被筛掉，候选只剩「今天」「金田」
        let result = vec![ranked("今天", "jin tian", 1.0, 7)];
        let mut prefix = vec![
            ranked("几", "ji", 0.0, 2),
            ranked("进", "jin", 1.0, 3),
        ];
        prefix_on_syllable_boundaries(&result, "jitnian", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["几"]);
    }

    #[test]
    fn a_corrected_word_does_not_drop_typed_sentences_as_junk() {
        // meiyuo：第一名「没有」是 yuo 当成 you 纠出来的；拿它当「打全了的整词」去筛硬凑的整句，
        // 照着打的「没雨哦」就整个没了
        let mut corrected = ranked("没有", "mei you", 1.0, 6);
        corrected.score = -8.0;
        let mut typed = ranked("没雨哦", "mei yu o", 0.0, 6);
        typed.words = [("没", "mei"), ("雨", "yu"), ("哦", "o")]
            .iter()
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.to_string(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        typed.score = -20.0;
        let mut result = vec![corrected, typed];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(result.iter().any(|c| c.text == "没雨哦"));
    }

    #[test]
    fn corrections_do_not_take_the_typed_sentences_places() {
        // 纠错只能「加」候选：照着打的整句按纠错关着时的名额留
        let sentence = |text: &str, pinyin: &str, parts: &[(&str, &str)], typos: f32, score: f64| {
            let mut c = ranked(text, pinyin, typos, 8);
            c.words = parts
                .iter()
                .map(|(t, p)| CandidateWord {
                    text: t.to_string(),
                    pinyin: p.to_string(),
                    freq: 1000.0,
                    known: true,
                })
                .collect();
            c.score = score;
            c
        };
        let texts = |result: &[Candidate]| result.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
        // zhichied：三条纠错的整句占满名额以后只再留一条照着打的，被 a、o、e 简拼读出来的「支持耳朵」占了，
        // 纠错关着时有的「支持额度」就没了
        let mut result = vec![
            sentence("支持得", "zhi chi de", &[("支持", "zhi chi"), ("得", "de")], 1.0, -10.0),
            sentence("智齿的", "zhi chi de", &[("智齿", "zhi chi"), ("的", "de")], 1.0, -10.5),
            sentence("只吃的", "zhi chi de", &[("只吃", "zhi chi"), ("的", "de")], 1.0, -11.0),
            sentence("支持耳朵", "zhi chi E d", &[("支持", "zhi chi"), ("耳朵", "E d")], 0.0, -12.0),
            sentence("支持额度", "zhi chi e du", &[("支持", "zhi chi"), ("额度", "e du")], 0.0, -12.5),
        ];
        compose_candidates(&mut result, Vec::new(), 20);
        assert!(texts(&result).contains(&"支持额度".to_string()), "{:?}", texts(&result));
        // tebieel：排第一的是纠错出来的「特别辣」（te bie la），按它的三个音节算名额就少一个，照着打的「特别饿了」没了
        let mut result = vec![
            ranked("特别辣", "te bie la", 1.0, 7),
            sentence("特别二了", "te bie E l", &[("特别", "te bie"), ("二了", "E l")], 0.0, -12.0),
            sentence("特别而来", "te bie E l", &[("特别", "te bie"), ("而来", "E l")], 0.0, -12.5),
            sentence("特别饿了", "te bie e le", &[("特别", "te bie"), ("饿了", "e le")], 0.0, -13.0),
        ];
        compose_candidates(&mut result, Vec::new(), 20);
        assert!(texts(&result).contains(&"特别饿了".to_string()), "{:?}", texts(&result));
    }

    #[test]
    fn a_long_tail_completion_is_not_mistaken_for_jianpin() {
        // daziy：第一名「打字员」的末音节是补全出来的（y -> yuan），比字母多三个。以前只看长度就当成简拼、
        // 句首词整个不筛：纠错出来的「带」（dai）留着，排到 da 的常用字前面
        let mut top = ranked("打字员", "da zi yuan", 0.0, 5);
        top.features.prefix_completion = 3.0;
        let result = vec![top];
        let mut prefix = vec![
            ranked("打字", "da zi", 0.0, 4),
            ranked("带", "dai", 1.0, 3),
            ranked("大", "da", 0.0, 2),
            ranked("打", "da", 0.0, 2),
        ];
        prefix_on_syllable_boundaries(&result, "daziy", &mut prefix);
        let texts: Vec<&str> = prefix.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["打字", "打", "大"], "纠错的句首字去掉，照着打的按音节边界留");

        // 真的简拼（zgrm -> 中国人民）照旧不按边界筛
        let mut top = ranked("中国人民", "zhong guo ren min", 0.0, 4);
        top.features.full_jianpin = 1.0;
        let result = vec![top];
        let mut prefix = vec![ranked("中国", "zhong guo", 0.0, 2)];
        prefix_on_syllable_boundaries(&result, "zgrm", &mut prefix);
        assert_eq!(prefix.len(), 1);
    }

    #[test]
    fn a_typed_prefix_word_wins_over_the_same_word_from_a_correction() {
        // lingjias：句首词「凌驾」（ling jia，s 留着接着打）和把 s 当成多按的键纠出来的整词「凌驾」字一样。
        // 留照着打的句首词：以前它被纠错的整词去重掉，选「凌驾」会把刚打的 s 吞掉
        let mut top = ranked("零假设", "ling jia she", 0.0, 8);
        top.score = -10.0;
        let mut corrected = ranked("凌驾", "ling jia", 1.0, 8);
        corrected.score = -18.0;
        let mut result = vec![top, corrected];
        let prefix = vec![ranked("凌驾", "ling jia", 0.0, 7), ranked("令", "ling", 0.0, 4)];
        compose_candidates(&mut result, prefix, 10);
        let got: Vec<(&str, usize, f32)> = result
            .iter()
            .map(|c| (c.text.as_str(), c.consumed, c.features.typo_count))
            .collect();
        assert_eq!(got, [("零假设", 8, 0.0), ("凌驾", 7, 0.0), ("令", 4, 0.0)]);

        // 排第一的本身是纠错的（chaoxik 的「抄袭」，k 当成多按的键）：它是正经候选，不让给同字的句首词；
        // 后面同字的纠错词（超细）照样让给照着打的句首词
        let mut top = ranked("抄袭", "chao xi", 1.0, 7);
        top.score = -8.0;
        let mut other = ranked("超细", "chao xi", 1.0, 7);
        other.score = -15.0;
        let mut result = vec![top, other];
        let prefix = vec![
            ranked("抄袭", "chao xi", 0.0, 6),
            ranked("超细", "chao xi", 0.0, 6),
            ranked("抄", "chao", 0.0, 4),
        ];
        compose_candidates(&mut result, prefix, 10);
        let got: Vec<(&str, usize)> = result.iter().map(|c| (c.text.as_str(), c.consumed)).collect();
        assert_eq!(got, [("抄袭", 7), ("超细", 6), ("抄", 4)]);
    }

    #[test]
    fn a_corrected_head_word_does_not_take_the_second_slot() {
        // 第一名是纠错出来的长整句时，它的开头词也是纠错的，不放到第二位压照着打的整句
        let sentence = |text: &str, words: &[(&str, &str)], typos: f32, score: f64| {
            let mut c = ranked(text, "", typos, 8);
            c.words = words
                .iter()
                .map(|(t, p)| CandidateWord {
                    text: t.to_string(),
                    pinyin: p.to_string(),
                    freq: 1000.0,
                    known: true,
                })
                .collect();
            c.pinyin = words.iter().map(|w| w.1).collect::<Vec<_>>().join(" ");
            c.score = score;
            c
        };
        let corrected = sentence("借给妈妈", &[("借给", "jie gei"), ("妈妈", "ma ma")], 1.0, -10.0);
        let typed = sentence("记得给妈妈", &[("记得", "ji de"), ("给", "gei"), ("妈妈", "ma ma")], 0.0, -12.0);
        let mut head = ranked("借给", "jie gei", 1.0, 4);
        head.score = -11.0;
        let mut result = vec![corrected, typed];
        compose_candidates(&mut result, vec![head], 10);
        let texts: Vec<&str> = result.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts[1], "记得给妈妈", "{texts:?}");
    }

    #[test]
    fn fuzzy_word_goes_after_a_typed_whole_word() {
        // penyou：照着打的「喷油」是词库里的词，模糊音兜底的「朋友」排它后面
        let mut fuzzy = ranked("朋友", "pen you", 0.0, 6);
        fuzzy.features.fuzzy = true;
        fuzzy.score = -5.0;
        let mut typed = ranked("喷油", "pen you", 0.0, 6);
        typed.score = -9.0;
        let mut list = vec![fuzzy.clone(), typed.clone()];
        fuzzy_after_exact_word(&mut list);
        let texts: Vec<&str> = list.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, ["喷油", "朋友"]);
        assert!(list[0].score >= list[1].score);

        // shengme：照着打只能两个字硬凑，模糊音的「什么」照旧排第一
        typed.words = ["生", "么"]
            .iter()
            .zip(["sheng", "me"])
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.into(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        let mut list = vec![fuzzy.clone(), typed.clone()];
        fuzzy_after_exact_word(&mut list);
        assert_eq!(list[0].text, "朋友");

        // 用户选过的模糊音词不挪
        typed = ranked("喷油", "pen you", 0.0, 6);
        fuzzy.features.history_use_count = 1.0;
        let mut list = vec![fuzzy, typed];
        fuzzy_after_exact_word(&mut list);
        assert_eq!(list[0].text, "朋友");
    }

    #[test]
    fn fuzzy_fallback_word_does_not_drop_the_typed_sentence() {
        // ninke 接着上文打：模糊音兜底加的「宁可」（ning ke）排第一时，照着打的「您 | 可」不能被当成硬凑的整句筛掉
        let mut fuzzy = ranked("宁可", "nin ke", 0.0, 5);
        fuzzy.features.fuzzy = true;
        fuzzy.score = -10.0;
        let mut typed = ranked("您可", "nin ke", 0.0, 5);
        typed.words = ["您", "可"]
            .iter()
            .zip(["nin", "ke"])
            .map(|(t, p)| CandidateWord {
                text: t.to_string(),
                pinyin: p.into(),
                freq: 1000.0,
                known: true,
            })
            .collect();
        typed.score = -20.0;
        let mut result = vec![fuzzy.clone(), typed.clone()];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(result.iter().any(|c| c.text == "您可"), "照着打的整句被筛掉了");

        // 照着打的整词排第一时，差得多的硬凑整句照旧筛掉（你好 vs 泥 | 好）
        fuzzy.features.fuzzy = false;
        let mut result = vec![fuzzy, typed];
        compose_candidates(&mut result, Vec::new(), 10);
        assert!(!result.iter().any(|c| c.text == "您可"));
    }

    #[test]
    fn nnlm_picks_cap_scored_chars() {
        let long = "一二三四五六七八九十".repeat(4); // 40 个字
        let paths: Vec<BeamPath> = (0..8)
            .map(|i| {
                // 前四条只在最后一个字上不同（共用前缀，几乎不多算），后四条整句都不一样
                let text = if i < 4 {
                    format!("{long}{i}")
                } else {
                    format!("{i}{long}")
                };
                beam_path(&[(text.as_str(), "x", 0, 0, true)])
            })
            .collect();
        let order: Vec<usize> = (0..8).collect();
        // 41 + 1 + 1 + 1 = 44 个字，再来一条就 85 个，超过上限
        assert_eq!(nnlm_picks(&paths, &order, 8), vec![0, 1, 2, 3]);
        // 至少两条
        let order = vec![4, 5, 6];
        assert_eq!(nnlm_picks(&paths, &order, 8), vec![4, 5]);
        assert_eq!(nnlm_picks(&paths, &order, 1), vec![4]);
    }

    #[test]
    fn the_model_also_scores_another_syllable_split() {
        // qiebuhuifei：挑给模型的 8 条全是 qie bu hui fei，切成 qi e 的「企鹅不会飞」排第十一，也要让模型看一眼
        let mut paths: Vec<BeamPath> = ["且", "切", "窃", "怯", "妾", "茄", "惬", "箧", "锲", "郄"]
            .iter()
            .map(|head| beam_path(&[(head, "qie", 0, 0, true), ("不", "bu", 0, 0, true), ("会飞", "hui fei", 0, 0, true)]))
            .collect();
        // 简拼读出来的另一种切法不算（q ie 不是正经读法）
        let mut abbreviated = beam_path(&[("去", "q", 1, 0, true), ("耶不会飞", "ie bu hui fei", 0, 0, false)]);
        abbreviated.jianpin = true;
        paths.push(abbreviated);
        paths.push(beam_path(&[("企鹅", "qi e", 0, 0, true), ("不", "bu", 0, 0, true), ("会飞", "hui fei", 0, 0, true)]));
        for (k, p) in paths.iter_mut().enumerate() {
            p.score = -20.0 - k as f64 * 0.1;
        }
        let order: Vec<usize> = (0..paths.len()).collect();
        let (picked, plain) = nnlm_targets(&paths, &order, 8);
        assert_eq!(picked, [0, 1, 2, 3, 4, 5, 6, 7, 11]);
        assert_eq!(plain, picked.len());
        // 挑出来的里面已经有 qi e 了，就不再加
        let order: Vec<usize> = [11, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into();
        let (picked, _) = nnlm_targets(&paths, &order, 8);
        assert_eq!(picked, [11, 0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn corrections_do_not_take_the_typed_paths_nnlm_slots() {
        // 接着「新年快乐」打 wanshir：纠错开着时「三十日」排第二，以前占了模型打分的一个名额，排第九、模型最看好的
        // 「万事如」没轮上，开关纠错时排第一的整句不一样
        let typed: Vec<BeamPath> = ["完事儿", "晚事儿", "玩事儿", "万事儿", "完事如", "完事人", "完诗人", "万事如", "万事人"]
            .iter()
            .enumerate()
            .map(|(k, text)| {
                let mut p = beam_path(&[(text, "wan shi r", 0, 0, true)]);
                p.score = -21.0 - k as f64 * 0.1;
                p
            })
            .collect();
        let order = |paths: &[BeamPath]| {
            let mut order: Vec<usize> = (0..paths.len()).collect();
            order.sort_by(|&a, &b| paths[b].score.total_cmp(&paths[a].score));
            order
        };
        let (off, off_plain) = nnlm_targets(&typed, &order(&typed), 8);
        assert_eq!(off_plain, off.len());
        let mut with_typo = typed.clone();
        let mut corrected = beam_path(&[("三十日", "san shi ri", 0, 1, true)]);
        corrected.typos = 1;
        corrected.score = -21.05;
        with_typo.push(corrected);
        let (on, on_plain) = nnlm_targets(&with_typo, &order(&with_typo), 8);
        assert_eq!(on[..on_plain], off[..], "没纠错的挑出来的一样");
        assert_eq!(on[on_plain..], [9], "纠错的另外打分");
        // 全是纠错出来的（字母读不通）：照样挑
        let (all, all_plain) = nnlm_targets(&with_typo[9..], &[0], 8);
        assert_eq!((all, all_plain), (vec![0], 1));
    }

    #[test]
    fn ltr_valid_reflects_ranker() {
        struct NullLtr;
        impl crate::rank::LtrModel for NullLtr {
            fn score(&self, _feature: &Feature) -> f32 {
                0.0
            }
        }
        let lexicon: Arc<dyn Lexicon> =
            Arc::new(MemoryLexicon::from_tsv_str("xian\t先\t1000\n").unwrap());
        let lm: Arc<dyn LanguageModel> = Arc::new(BigramLm::default());
        let ranker = Arc::new(LinearRanker::default().with_ltr(Arc::new(NullLtr), 1.0));
        let e = Engine::new(lexicon, lm).with_ranker(ranker);
        let cands = e.input("xian");
        assert!(!cands.is_empty());
        assert_eq!(cands[0].features.ltr_valid, 1.0);
    }
}

#[cfg(test)]
mod peer_learning {
    use super::*;

    /// Windows 上每个应用进程各有一个引擎：A 学到的存盘后，开着的 B 读回来（不重开）就排到第一。
    #[test]
    fn another_engine_learning_merged_from_disk_ranks_first() {
        let tsv = "shi\t是\t1000\nshi\t时\t500\nshi\t事\t400\nshi\t十\t300\n";
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap());
            let lm: Arc<dyn LanguageModel> = Arc::new(lm::BigramLm::default());
            Engine::new(lexicon, lm)
        };
        let top = |e: &Engine| e.input("shi")[0].text.clone();
        let dir = std::env::temp_dir().join(format!("wowtype-peer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (user, history) = (dir.join("user.tsv"), dir.join("history.tsv"));

        let b = make();
        let first = top(&b);
        b.record_selection_with_pinyin(&first, Some("shi"));
        b.save_user_dict(&user).unwrap();
        b.save_history(&history).unwrap();

        let a = make();
        a.load_user_dict(&user).unwrap();
        a.load_history(&history).unwrap();
        for _ in 0..6 {
            let third = a.input("shi")[2].text.clone();
            a.record_selection_with_pinyin(&third, Some("shi"));
        }
        let learned = top(&a);
        assert_ne!(learned, first);
        a.save_user_dict(&user).unwrap();
        a.save_history(&history).unwrap();

        b.load_user_dict(&user).unwrap();
        b.load_history(&history).unwrap();
        assert_eq!(top(&b), learned);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A 里 Ctrl+Delete 忘掉的词：开着的 B 合并以后也忘了，B 存盘、A 再合并也不会回来；
    /// 之后在 B 里又选了（忘掉以后又要了），A 合并以后又有了。
    #[test]
    fn forgotten_word_stays_forgotten_across_engines() {
        let tsv = "ni hao\t你好\t1000\n";
        let make = || {
            let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon::MemoryLexicon::from_tsv_str(tsv).unwrap());
            let lm: Arc<dyn LanguageModel> = Arc::new(lm::BigramLm::default());
            Engine::new(lexicon, lm)
        };
        let dir = std::env::temp_dir().join(format!("wowtype-forget-peer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (user, history) = (dir.join("user.tsv"), dir.join("history.tsv"));
        let save = |e: &Engine| {
            e.load_history(&history).ok();
            e.load_user_dict(&user).ok();
            e.save_user_dict(&user).unwrap();
            e.save_history(&history).unwrap();
        };
        let merge = |e: &Engine| {
            e.load_history(&history).unwrap();
            e.load_user_dict(&user).unwrap();
        };
        let has = |e: &Engine| e.user_words().iter().any(|(_, w, _)| w == "我特") || e.history_count("我特") > 0;

        let a = make();
        let b = make();
        a.add_user_word("wo te", "我特", 5000.0).unwrap();
        a.set_context("我特");
        a.record_selection("你好");
        a.record_selection("我特");
        save(&a);
        merge(&b);
        assert!(has(&b), "B 合并到了 A 学的词");

        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(a.forget_word("我特"));
        save(&a);
        assert!(std::fs::read_to_string(&history).unwrap().contains("f\t我特\t"), "忘掉的词写进输入习惯");
        merge(&b);
        assert!(!has(&b), "B 合并以后也忘了");
        assert_eq!(b.pair_count(), 0, "和它有关的搭配也去掉");
        save(&b);
        merge(&a);
        assert!(!has(&a), "B 存过以后 A 合并也不会回来");
        assert!(!std::fs::read_to_string(&user).unwrap().contains("我特"));

        // 选了又退格撤销：还算忘掉的
        let start = b.learn_mark();
        b.record_selection_with_pinyin("我特", Some("wo te"));
        let end = b.learn_mark();
        assert!(b.undo_learning(start, end));
        save(&b);
        merge(&a);
        assert!(!has(&a), "撤销了的那次不算又要了");

        // 忘掉以后在 B 里又选了：又要了，A 合并以后有了，忘掉的记录也不写了
        std::thread::sleep(std::time::Duration::from_millis(5));
        b.record_selection_with_pinyin("我特", Some("wo te"));
        save(&b);
        merge(&a);
        assert!(a.history_count("我特") > 0, "又选过的热度合并回来");
        assert!(!a.is_forgotten("我特"));
        assert!(!std::fs::read_to_string(&history).unwrap().contains("f\t我特\t"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
