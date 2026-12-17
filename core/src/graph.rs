//! 音节图：把输入串切成所有合法音节序列（DAG）。
//!
//! 每条边消耗一个音节（全拼）或一个首字母（简拼）。隔音符产生的强制边界
//! 会禁止跨过该位置的边；儿化边会消耗掉尾部的 r，并把音节标记为儿化。

use crate::syllable::{
    has_vowel, is_jianpin_letter, jianpin_digraph, jianpin_vowel, parse, ParsedInput, Syllable,
    SyllableQuery, MAX_SYLLABLE_LEN, SYLLABLES,
};

/// 建图模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphMode {
    /// 只允许完整音节。
    Full,
    /// 只允许每个音节取首字母（a、o、e 也算：aq 安全、oz 欧洲、eq 而且）。
    Jianpin,
    /// 同时允许两种边（会产生较多路径，默认不用于 Engine）。
    Mixed,
}

/// 建图选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphOptions {
    pub mode: GraphMode,
    pub allow_erhua: bool,
    /// 是否加纠错边（按错相邻键、两键按反、多按/漏按一个键）。只对全拼生效。
    pub typo: bool,
    /// 是否给尾部没打完的音节加补全边（nih -> ni + hao）。只对全拼生效。
    pub completion: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            mode: GraphMode::Full,
            allow_erhua: true,
            typo: false,
            completion: false,
        }
    }
}

/// 一条边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub start: usize,
    pub end: usize,
    pub kind: EdgeKind,
    /// 这条边是纠错得来的（与实际按键差一处）。
    pub typo: bool,
    /// 纠错是「两键按反」（ie / ei、uo / ou），比按错一个键少罚，见 BeamConfig::swap_discount。
    pub swap: bool,
    /// 补全边：音节比实际输入多出的字母数（0 表示不是补全）。
    pub completion: u8,
}

/// 边的类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeKind {
    Full {
        syllable: Syllable,
        erhua: bool,
    },
    Jianpin {
        letter: u8,
    },
    /// 跨音节的两键按反（nhiao -> ni hao）：一条边消耗两个音节。
    Pair {
        first: Syllable,
        second: Syllable,
        /// 两个音节的交界：按反的是 mid - 1 和 mid 两个字母，前一个音节用掉 [start, mid) 里除了 mid - 1 的字母再加上 mid
        /// 那个字母。束搜索拆开这条边时，前一个词停在这里（[`crate::beam`] 的 `Link`）。
        mid: usize,
    },
}

impl Edge {
    /// 第一个音节的查询（Pair 边还有第二个，见 push_queries）。
    pub fn query(&self) -> SyllableQuery {
        match self.kind {
            EdgeKind::Full { syllable, erhua } => SyllableQuery::Full {
                id: syllable.id,
                erhua,
            },
            EdgeKind::Jianpin { letter } => SyllableQuery::Jianpin { letter },
            EdgeKind::Pair { first, .. } => SyllableQuery::Full {
                id: first.id,
                erhua: false,
            },
        }
    }

    /// 把这条边的所有音节查询追加到 out。
    pub fn push_queries(&self, out: &mut Vec<SyllableQuery>) {
        out.push(self.query());
        if let EdgeKind::Pair { second, .. } = self.kind {
            out.push(SyllableQuery::Full {
                id: second.id,
                erhua: false,
            });
        }
    }

    pub fn is_jianpin(&self) -> bool {
        matches!(self.kind, EdgeKind::Jianpin { .. })
    }

    /// 供日志/未知词兜底使用的文本：打的字母（只打了首字母的 a、o、e 在查询里是大写，这里照样小写）。
    pub fn display(&self) -> String {
        let mut queries = Vec::with_capacity(2);
        self.push_queries(&mut queries);
        queries
            .into_iter()
            .map(SyllableQuery::display)
            .collect::<Vec<_>>()
            .join("")
            .to_ascii_lowercase()
    }

    pub fn syllable_count(&self) -> usize {
        match self.kind {
            EdgeKind::Pair { .. } => 2,
            _ => 1,
        }
    }
}

/// 音节图。
#[derive(Clone, Debug)]
pub struct SyllableGraph {
    input: ParsedInput,
    edges: Vec<Vec<Edge>>,
    mode: GraphMode,
}

/// [`SyllableGraph::tail_initials`]：前面打全、最后几个字打首字母的读法最多几个字。用到它的只有词库里的词
/// （[`crate::Engine`] 不加几个词拼的），常用词（词频 1000 以上）里超过八个字的雾凇不到两百个、万象只有一个；
/// 长句打到一半就不用再多搜一遍（带神经语言模型时每键平均要多一毫秒）。
pub const TAIL_WORD_MAX_SYLLABLES: usize = 8;

impl SyllableGraph {
    /// 从输入串直接建图。
    pub fn from_str(
        input: &str,
        options: GraphOptions,
    ) -> Result<Self, crate::syllable::ParseError> {
        let parsed = parse(input)?;
        Ok(Self::build(&parsed, options))
    }

    /// 用已解析的输入建图。
    pub fn build(input: &ParsedInput, options: GraphOptions) -> Self {
        let n = input.len();
        let mut edges = vec![Vec::new(); n + 1];

        if matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_full_edges(input, options.allow_erhua, &mut edges);
        }
        if matches!(options.mode, GraphMode::Jianpin | GraphMode::Mixed) {
            let mixed = options.mode == GraphMode::Mixed;
            build_jianpin_edges(input, mixed, &mut edges);
        }
        if options.typo && matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_typo_edges(input, &mut edges);
        }
        if options.completion && matches!(options.mode, GraphMode::Full | GraphMode::Mixed) {
            build_completion_edges(input, &mut edges);
        }

        Self {
            input: input.clone(),
            edges,
            mode: options.mode,
        }
    }

    /// 前面照着全拼打全、最后几个字母各当一个字的首字母的那张图（[`GraphMode::Mixed`]，罚分和全拼混简拼一样）。
    ///
    /// 常用词前面打全、最后几个字只打首字母（`dianhuahm` 电话号码、`shipaq` 食品安全）时，全拼常常换个切法就把
    /// 这几个字母吞了：a、o、e 并进前一个音节（`xinxiaq` 读成 xin xia q，「信息安全」出不来），声母并进前一个音节的
    /// 韵尾（`bangy` 读成 bang y，「半个月」），两个首字母读成一个 zh（`baozh`，「包装盒」），最后两个字母本身就是
    /// 一个音节（`shejifa` 的 fa，「设计方案」；`shipaq` 的 pa，「食品安全」）。全拼读得通，
    /// [`Self::explained_by_pinyin`]、[`Self::typed_in_full`] 就说不用再试简拼，这个词整个出不来。
    ///
    /// 图上只有两种边：到倒数第二个字母为止的全拼音节（不纠错、不补全、不要没有元音的 ng、hm），和末尾一串都能当
    /// 首字母（声母或 a、o、e）的字母各一条首字母边（第一个字母除外：总要先有一个打全的音节）。所以每条路都是
    /// 前面打全、后面打首字母，最后两个字母一定当首字母。最后两个字母有一个不是首字母、前面照着全拼接不上、
    /// 最少也超过 [`TAIL_WORD_MAX_SYLLABLES`] 个音节时不给。
    pub fn tail_initials(input: &ParsedInput) -> Option<Self> {
        let n = input.len();
        if n < 3 {
            return None;
        }
        let letters = &input.letters;
        let initial = |b: u8| is_jianpin_letter(b) || jianpin_vowel(b).is_some();
        // 末尾连着都能当首字母的从哪儿开始
        let tail = letters.iter().rposition(|&b| !initial(b)).map_or(1, |i| i + 1);
        let head = n - 2;
        if tail > head {
            return None;
        }
        let mut edges = vec![Vec::new(); n + 1];
        build_full_edges(input, false, &mut edges);
        for from in &mut edges {
            from.retain(|e| {
                e.end <= head && matches!(e.kind, EdgeKind::Full { syllable, .. } if has_vowel(syllable.text))
            });
        }
        for (pos, &letter) in letters.iter().enumerate().skip(tail) {
            add_edge(
                &mut edges,
                Edge {
                    start: pos,
                    end: pos + 1,
                    kind: EdgeKind::Jianpin {
                        letter: jianpin_vowel(letter).unwrap_or(letter),
                    },
                    typo: false,
                    swap: false,
                    completion: 0,
                },
            );
        }
        // 最少几个音节：走不到最后、或者超过 TAIL_WORD_MAX_SYLLABLES 个字的不给
        let mut fewest = vec![usize::MAX; n + 1];
        fewest[0] = 0;
        for pos in 0..n {
            if fewest[pos] < usize::MAX {
                for e in &edges[pos] {
                    fewest[e.end] = fewest[e.end].min(fewest[pos] + 1);
                }
            }
        }
        if fewest[n] > TAIL_WORD_MAX_SYLLABLES {
            return None;
        }
        Some(Self {
            input: input.clone(),
            edges,
            mode: GraphMode::Mixed,
        })
    }

    /// 双拼解码已经确定了每段的边界。只有没凑齐一对键的末段允许补全。
    pub(crate) fn from_shuangpin(pinyin: &str, pairs: usize) -> Self {
        let mut input = ParsedInput {
            letters: Vec::with_capacity(pinyin.len()),
            forced_boundaries: Vec::new(),
            erhua_at: Vec::new(),
        };
        for syllable in pinyin.split('\'') {
            if !input.letters.is_empty() {
                input.forced_boundaries.push(input.len());
            }
            input.letters.extend_from_slice(syllable.as_bytes());
        }
        let mut edges = vec![Vec::new(); input.len() + 1];
        let mut start = 0;
        for (i, end) in input
            .forced_boundaries
            .iter()
            .copied()
            .chain(std::iter::once(input.len()))
            .enumerate()
        {
            if let Some(syllable) = syllable_of(&input.letters[start..end]) {
                add_edge(&mut edges, full_edge(start, end, syllable, false));
            }
            if i == pairs {
                add_completion_edges(&input, start, &mut edges);
            }
            start = end;
        }
        Self {
            input,
            edges,
            mode: GraphMode::Full,
        }
    }

    /// 输入长度（节点数 = len + 1）。
    pub fn len(&self) -> usize {
        self.input.len()
    }

    pub fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    pub fn mode(&self) -> GraphMode {
        self.mode
    }

    pub fn input(&self) -> &ParsedInput {
        &self.input
    }

    pub fn edges_from(&self, pos: usize) -> &[Edge] {
        self.edges.get(pos).map(Vec::as_slice).unwrap_or(&[])
    }

    /// 是否存在从 0 到 n 的完整路径。
    pub fn has_complete_path(&self) -> bool {
        self.has_path(|_| true)
    }

    /// 不靠纠错边能否走完（补全可以）。
    pub fn has_path_without_typo(&self) -> bool {
        self.has_path(|e| !e.typo)
    }

    /// 不靠纠错边、补全边能否走完。
    pub fn has_exact_path(&self) -> bool {
        self.has_path(|e| !e.typo && e.completion == 0)
    }

    /// 整串是照着全拼打全了的，不用再试简拼：不靠纠错、补全走得完，读法也像话（见 [`Self::readings`]），
    /// 而且不全是单个字母的音节：`oe` 读得成 o'e（哦呃），可也是「偶尔」的两个首字母。
    pub fn typed_in_full(&self, medial_erhua: bool) -> bool {
        self.readings(true, medial_erhua) & 0b111_011 != 0
    }

    /// 全拼加上最后一个没打完的音节（补全）说得通，不用再试简拼：不靠纠错走得完，读法也像话，
    /// 而且末尾不是两个以上单独的首字母：`aq` 读得成 a'q(i)（阿七），可也是「安全」的首字母；`zhuyiaq` 一样。
    pub fn explained_by_pinyin(&self, medial_erhua: bool) -> bool {
        self.readings(false, medial_erhua) & 0b011_011 != 0
    }

    /// `[start, end)` 这段字母全当首字母时，有几处 a、o、e 和前一个字母本来拼得成一个音节（zmeb 的 me、tahm 的 ta）：
    /// 多半就是打全了的那个音节（怎么办、他还没），不是两个字的首字母。用户自己用隔音符隔开的不算。
    pub fn split_syllables(&self, start: usize, end: usize) -> usize {
        let letters = &self.input.letters;
        (start.max(1)..end)
            .filter(|&p| jianpin_vowel(letters[p]).is_some())
            .filter(|p| !self.input.forced_boundaries.contains(p))
            .filter(|&p| syllable_of(&letters[p - 1..=p]).is_some())
            .count()
    }

    /// 不靠纠错边、从头走到尾的路有哪几种（`exact` 时补全边也不走）。每种是返回值里的一位
    /// `tail + 3 * solid`：`tail` 是末尾连着几个单独的首字母（2 是两个以上），`solid` 是路上有没有像样的音节。
    ///
    /// 「合法」的音节不都是用户会那么打的，这几种不走：
    ///
    /// - 没有元音的 ng、hm、hng（[`has_vowel`]）。以前算数，默认词库打 `ng` 就没有「那个」，`dianhuahm` 没有「电话号码」，
    ///   `wohm` 第一个是纠错出来的「呃欧美」；
    /// - 单个字母的儿化：`ar` 是「爱人」，没人打「啊儿」；
    /// - `medial_erhua` 为 false 时，句中的 r 不当儿化：`shurf`、`shurfa` 里的 r 多半是「入」的声母（#330）。
    ///   末尾的 r（huar、wanr）和隔音符写出来的儿化（hua'r）照旧算。
    fn readings(&self, exact: bool, medial_erhua: bool) -> u8 {
        let n = self.input.len();
        let letters = &self.input.letters;
        let plausible = |e: &Edge| match e.kind {
            EdgeKind::Full { syllable, erhua } => {
                let typed_r = erhua && letters.get(e.end - 1) == Some(&b'r');
                has_vowel(syllable.text)
                    && !(typed_r && e.end - e.start == 2)
                    && (medial_erhua || !typed_r || e.end == n)
            }
            _ => true,
        };
        // 只用掉一个首字母：一个字母，或者 zh / ch / sh
        let one_initial = |e: &Edge| match letters[e.start..e.end] {
            [_] => true,
            [a, b] => jianpin_digraph(a, b).is_some(),
            _ => false,
        };
        let mut seen = vec![0u8; n + 1];
        seen[0] = 1;
        for pos in 0..n {
            let here = seen[pos];
            for e in &self.edges[pos] {
                if here == 0 || e.typo || (exact && e.completion > 0) || !plausible(e) {
                    continue;
                }
                for kind in (0..6u8).filter(|k| here & (1 << k) != 0) {
                    let (tail, solid) = (kind % 3, kind / 3);
                    let next = if one_initial(e) {
                        (tail + 1).min(2) + 3 * solid
                    } else {
                        3
                    };
                    seen[e.end] |= 1 << next;
                }
            }
        }
        seen[n]
    }

    fn has_path(&self, allow: impl Fn(&Edge) -> bool) -> bool {
        let n = self.input.len();
        if n == 0 {
            return true;
        }
        let mut reachable = vec![false; n + 1];
        reachable[n] = true;
        for pos in (0..n).rev() {
            reachable[pos] = self.edges[pos].iter().any(|e| allow(e) && reachable[e.end]);
        }
        reachable[0]
    }

    /// 枚举全部完整切分（最多 limit 条，避免歧义输入爆炸）。
    pub fn segmentations(&self, limit: usize) -> Vec<Vec<Edge>> {
        let mut out = Vec::new();
        if limit == 0 || !self.has_complete_path() {
            return out;
        }
        let mut path = Vec::new();
        self.dfs(0, &mut path, &mut out, limit);
        out
    }

    fn dfs(&self, pos: usize, path: &mut Vec<Edge>, out: &mut Vec<Vec<Edge>>, limit: usize) {
        if out.len() >= limit {
            return;
        }
        if pos == self.input.len() {
            out.push(path.clone());
            return;
        }
        for edge in self.edges_from(pos) {
            path.push(*edge);
            self.dfs(edge.end, path, out, limit);
            path.pop();
            if out.len() >= limit {
                return;
            }
        }
    }
}

fn add_edge(edges: &mut [Vec<Edge>], edge: Edge) {
    let bucket = &mut edges[edge.start];
    // 同一段、同一个音节只留一条：精确边先加，纠错边遇到同样的音节就不再加
    if let Some(e) = bucket
        .iter_mut()
        .find(|e| e.end == edge.end && e.kind == edge.kind)
    {
        if e.typo && edge.typo && edge.swap {
            e.swap = true;
        }
    } else {
        bucket.push(edge);
    }
}

fn full_edge(start: usize, end: usize, syllable: Syllable, erhua: bool) -> Edge {
    Edge {
        start,
        end,
        kind: EdgeKind::Full { syllable, erhua },
        typo: false,
        swap: false,
        completion: 0,
    }
}

/// 补全边：尾部 [start, n) 是某些音节的真前缀时，连一条到终点的边。
///
/// 一次搜索就覆盖所有补全，不必像以前那样对每个补全串各跑一遍。
fn build_completion_edges(input: &ParsedInput, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    for start in n.saturating_sub(MAX_SYLLABLE_LEN - 1)..n {
        if !input.forced_between(start, n) {
            add_completion_edges(input, start, edges);
        }
    }
}

fn add_completion_edges(input: &ParsedInput, start: usize, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    let tail = &input.letters[start..n];
    // 只打了声母（`fas` 的 s、`bush` 的 sh）：哪个韵母都一样可能，最多按缺 INITIAL_ONLY_COMPLETION 个字母扣
    let initial_only = match tail {
        [b] => is_jianpin_letter(*b),
        [a, b] => jianpin_digraph(*a, *b).is_some(),
        _ => false,
    };
    for text in crate::syllable::SYLLABLES {
        let bytes = text.as_bytes();
        if bytes.len() > tail.len() && bytes.starts_with(tail) {
            if let Some(syllable) = syllable_of(bytes) {
                let mut edge = full_edge(start, n, syllable, false);
                let missing = bytes.len() - tail.len();
                edge.completion = if initial_only { INITIAL_ONLY_COMPLETION.min(missing) } else { missing } as u8;
                add_edge(edges, edge);
            }
        }
    }
}

/// 最后一个字只打了声母（`fas` 的 s）时，补全最多按缺几个字母扣（每个 `completion_cost`）。
///
/// 按缺几个字母扣，`fas` 的「发生」（sheng 缺四个）比「发色」（se 缺一个）多扣 4.5，排到第十；`yiy` 的「一样」、
/// `shic` 的「市场」也在第十上下。只打了声母时哪个韵母都一样可能，多半是把这个字简拼了。都按一个算的话，
/// 截断一个字母的测试集（期望的词韵母都只有一个字母，`jianb` 是「箭步」）top1 掉 5.3 个百分点；
/// 最多按两个算只掉 0.4，评测集的句子、常用词每个字只打声母时想要的字排第一的比例照样升（docs/ENGINE.md「半成品输入」）。
const INITIAL_ONLY_COMPLETION: usize = 2;

/// QWERTY 键盘上的相邻键（同排左右 + 上下排斜邻）。
pub fn keyboard_neighbors(letter: u8) -> &'static [u8] {
    match letter {
        b'q' => b"wa",
        b'w' => b"qesa",
        b'e' => b"wrds",
        b'r' => b"etfd",
        b't' => b"rygf",
        b'y' => b"tuhg",
        b'u' => b"yijh",
        b'i' => b"uokj",
        b'o' => b"iplk",
        b'p' => b"ol",
        b'a' => b"sqwz",
        b's' => b"adwezx",
        b'd' => b"sferxc",
        b'f' => b"dgrtcv",
        b'g' => b"fhtyvb",
        b'h' => b"gjyubn",
        b'j' => b"hkuinm",
        b'k' => b"jliom",
        b'l' => b"kop",
        b'z' => b"xas",
        b'x' => b"zcsd",
        b'c' => b"xvdf",
        b'v' => b"cbfg",
        b'b' => b"vngh",
        b'n' => b"bmhj",
        b'm' => b"njk",
        _ => b"",
    }
}

fn is_neighbor(a: u8, b: u8) -> bool {
    keyboard_neighbors(a).contains(&b)
}

fn syllable_of(bytes: &[u8]) -> Option<Syllable> {
    crate::syllable::syllable_from_bytes(bytes)
}

/// 纠错边：每条边只纠一处。
///
/// - 替换：某个字母换成键盘上的相邻键（wrnti -> wenti）
/// - 对调：音节内相邻两键按反（zhnog -> zhong）
/// - 多按：多出来的那个键和前后某个键相同或相邻（haoo / haio -> hao）
/// - 漏按：补一个字母。音节中间漏的（zhng -> zhong）；后面还有字母的音节末尾漏的（zhomo -> zhoumo，
///   最后一个音节末尾漏的由补全负责）；第一个以后的音节开头漏的、剩下的读不通时（tiani -> tiandi）
/// - 跨音节对调：nhiao -> ni hao（Pair 边）
fn build_typo_edges(input: &ParsedInput, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    let letters = &input.letters;
    let mut buf: Vec<u8> = Vec::with_capacity(MAX_SYLLABLE_LEN + 1);
    let add = |edges: &mut [Vec<Edge>], start: usize, end: usize, syllable: Syllable| {
        let mut edge = full_edge(start, end, syllable, false);
        edge.typo = true;
        add_edge(edges, edge);
    };

    for start in 0..n {
        let max_end = (start + MAX_SYLLABLE_LEN + 1).min(n);
        for end in (start + 1)..=max_end {
            if input.forced_between(start, end) {
                continue;
            }
            let text = &letters[start..end];
            let len = text.len();

            if len <= MAX_SYLLABLE_LEN {
                // 替换和对调共用缓冲区，每次试完恢复原来的键。
                buf.clear();
                buf.extend_from_slice(text);
                for i in 0..len {
                    for &c in keyboard_neighbors(text[i]) {
                        buf[i] = c;
                        if let Some(s) = syllable_of(&buf) {
                            add(edges, start, end, s);
                        }
                    }
                    buf[i] = text[i];
                }
                // 音节内对调
                for i in 0..len.saturating_sub(1) {
                    if text[i] == text[i + 1] {
                        continue;
                    }
                    buf.swap(i, i + 1);
                    if let Some(s) = syllable_of(&buf) {
                        let mut edge = full_edge(start, end, s, false);
                        edge.typo = true;
                        edge.swap = true;
                        add_edge(edges, edge);
                    }
                    buf.swap(i, i + 1);
                }
            }

            // 多按一个键：只删和左右邻居相同或相邻的键，避免把正常字母当成多余
            if len >= 2 {
                for i in 0..len {
                    let c = text[i];
                    let left = (i > 0).then(|| text[i - 1]);
                    let right = (i + 1 < len).then(|| text[i + 1]);
                    let stray = [left, right]
                        .into_iter()
                        .flatten()
                        .any(|o| o == c || is_neighbor(o, c));
                    if !stray {
                        continue;
                    }
                    buf.clear();
                    buf.extend_from_slice(&text[..i]);
                    buf.extend_from_slice(&text[i + 1..]);
                    if let Some(s) = syllable_of(&buf) {
                        add(edges, start, end, s);
                    }
                }
            }

            // 漏按一个键：音节中间漏的（末尾、开头漏的见下面两段）
            if (2..MAX_SYLLABLE_LEN).contains(&len) {
                for &s in crate::syllable::missing_letter_syllables(text) {
                    add(edges, start, end, s);
                }
            }
            // 漏按音节最后一键（nai 打成 na、zhong 打成 zhon）：只补后面还有字母的音节，最后一个音节漏的交给补全
            if end < n && (2..MAX_SYLLABLE_LEN).contains(&len) {
                for &s in crate::syllable::missing_last_letter_syllables(text) {
                    add(edges, start, end, s);
                }
            }
            // 漏按后一个音节的第一个键（tiandi 打成 tiani、nichifan 打成 nihifan）：第一个音节开头漏的不补，
            // 剩下的读得通的不补（见 missing_first_letter_syllables）
            if start > 0 && len < MAX_SYLLABLE_LEN {
                let found = crate::syllable::missing_first_letter_syllables(text);
                // 前一个音节连上这串字母本身就是个音节（xi | u 是 xiu、hu | i 是 hui）：照着打读得通，不在音节中间补
                let inside = || {
                    (1..=MAX_SYLLABLE_LEN.min(start)).any(|k| {
                        let prev = &letters[start - k..start];
                        end - (start - k) <= MAX_SYLLABLE_LEN
                            && prev.iter().any(|b| b"aeiouv".contains(b))
                            && syllable_of(prev).is_some()
                            && syllable_of(&letters[start - k..end]).is_some()
                    })
                };
                if !found.is_empty() && !inside() {
                    // 前面是读得通的 an、en、in（还有 ian、uan）再加 g 时不补 g：pinguo 照着打是 pin | guo，
                    // 补成 ping | [g]uo 就是前后鼻音的读法，归模糊音管（和上面末尾不补 g 一样）
                    let nasal_g = letters[..start].ends_with(b"ng")
                        && (3..=MAX_SYLLABLE_LEN.min(start))
                            .any(|k| syllable_of(&letters[start - k..start - 1]).is_some());
                    for &s in found {
                        if !(nasal_g && s.initial_letter() == b'g') {
                            add(edges, start, end, s);
                        }
                    }
                }
            }
        }
    }

    // 跨音节对调：交换 k 与 k+1 后，在两者之间切开得到两个音节
    let mut swapped = letters.clone();
    for k in 0..n.saturating_sub(1) {
        if letters[k] == letters[k + 1] || input.forced_between(k, k + 2) {
            continue;
        }
        swapped.swap(k, k + 1);
        let a_min = (k + 1).saturating_sub(MAX_SYLLABLE_LEN);
        for a in a_min..=k {
            if input.forced_between(a, k + 1) {
                continue;
            }
            let Some(first) = syllable_of(&swapped[a..=k]) else {
                continue;
            };
            let b_max = (k + 1 + MAX_SYLLABLE_LEN).min(n);
            for b in (k + 2)..=b_max {
                if input.forced_between(k + 1, b) {
                    continue;
                }
                if let Some(second) = syllable_of(&swapped[k + 1..b]) {
                    add_edge(
                        edges,
                        Edge {
                            start: a,
                            end: b,
                            kind: EdgeKind::Pair { first, second, mid: k + 1 },
                            typo: true,
                            swap: true,
                            completion: 0,
                        },
                    );
                }
            }
        }
        swapped.swap(k, k + 1);
    }
}

fn build_full_edges(input: &ParsedInput, allow_erhua: bool, edges: &mut [Vec<Edge>]) {
    let n = input.len();
    for start in 0..n {
        let max_end = (start + MAX_SYLLABLE_LEN).min(n);
        for end in (start + 1)..=max_end {
            if input.forced_between(start, end) {
                continue;
            }
            // parse 保证是 ASCII，这里可以安全地做字节切片。
            let text = std::str::from_utf8(&input.letters[start..end]).expect("ASCII 输入");
            if let Some(syllable) = syllable_of(text.as_bytes()) {
                add_edge(edges, full_edge(start, end, syllable, false));
                if input.has_erhua(end) {
                    add_edge(edges, full_edge(start, end, syllable, true));
                }
            }

            // 尾部 r 儿化：huar -> hua + 儿化。er 本身是独立音节，不当作 e 的儿化。
            if allow_erhua && text.len() > 1 && text.ends_with('r') && text != "er" {
                let stem = &text[..text.len() - 1];
                if let Some(syllable) = syllable_of(stem.as_bytes()) {
                    add_edge(edges, full_edge(start, end, syllable, true));
                }
            }
        }
    }
}

/// 用隔音符单独隔出来的两字母声母（`zh'g` 的 zh、`g'sh` 的 sh）：只当一个声母，不再拆成 z、h 两个简拼。
/// 双拼的简拼一个键翻成一段（自然码 `vg` -> `zh'g`），拆开就成了三个音节。没有隔音符的 `zh` 照旧两种都算。
fn isolated_digraph(input: &ParsedInput, pos: usize) -> bool {
    let letters = &input.letters;
    let end = pos + 2;
    if end > letters.len() || jianpin_digraph(letters[pos], letters[pos + 1]).is_none() {
        return false;
    }
    let forced = |p: usize| input.forced_boundaries.contains(&p);
    (pos == 0 || forced(pos))
        && (end == letters.len() || forced(end))
        && (forced(pos) || forced(end))
}

/// 简拼边：每个声母（zh / ch / sh 也是一个）一条；a、o、e 可以是零声母音节的首字母（安全 aq、欧洲 oz、而且 eq），
/// 也给一条，`mixed`（全拼混简拼）时只在 [`vowel_starts_syllable`] 说得通的地方给。
fn build_jianpin_edges(input: &ParsedInput, mixed: bool, edges: &mut [Vec<Edge>]) {
    for (pos, &letter) in input.letters.iter().enumerate() {
        // zh/ch/sh 也可以只打声母：zhch -> 支持（z h 拆开的那条路照样保留）
        if let Some(&next) = input.letters.get(pos + 1) {
            if let Some(digraph) = jianpin_digraph(letter, next) {
                if !input.forced_between(pos, pos + 2) {
                    add_edge(
                        edges,
                        Edge {
                            start: pos,
                            end: pos + 2,
                            kind: EdgeKind::Jianpin { letter: digraph },
                            typo: false,
                            swap: false,
                            completion: 0,
                        },
                    );
                }
            }
        }
        let in_digraph =
            isolated_digraph(input, pos) || (pos > 0 && isolated_digraph(input, pos - 1));
        let vowel = jianpin_vowel(letter).filter(|_| !mixed || vowel_starts_syllable(input, edges, pos));
        let consonant = (is_jianpin_letter(letter) && !in_digraph).then_some(letter);
        if let Some(letter) = vowel.or(consonant) {
            add_edge(
                edges,
                Edge {
                    start: pos,
                    end: pos + 1,
                    kind: EdgeKind::Jianpin { letter },
                    typo: false,
                    swap: false,
                    completion: 0,
                },
            );
        }
    }
}

/// 全拼混简拼里，`pos` 上的 a、o、e 能不能是下一个字的首字母：在开头，或者前一个音节正好打全（zhu yi a q 注意安全），
/// 或者和前一个字母拼不成音节（xing q e 星期二）。
///
/// 别的都是前一个字母的韵母（yong z wen 里的 o、e）：也当成首字母的话每个元音多一条岔路，又慢又出怪词。
/// 整串都是首字母的（zyaq）另有只打首字母的图，不靠这里。`edges` 里已经有打全了的音节的边。
fn vowel_starts_syllable(input: &ParsedInput, edges: &[Vec<Edge>], pos: usize) -> bool {
    let Some(before) = pos.checked_sub(1) else {
        return true;
    };
    let pair = [input.letters[before], input.letters[pos]];
    input.forced_boundaries.contains(&pos)
        || !SYLLABLES.iter().any(|s| s.as_bytes().starts_with(&pair))
        || edges[pos.saturating_sub(MAX_SYLLABLE_LEN + 1)..pos]
            .iter()
            .flatten()
            .any(|e| e.end == pos && matches!(e.kind, EdgeKind::Full { .. }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(text: &str, mode: GraphMode) -> SyllableGraph {
        let parsed = parse(text).unwrap();
        SyllableGraph::build(
            &parsed,
            GraphOptions {
                mode,
                allow_erhua: true,
                typo: false,
                completion: false,
            },
        )
    }

    fn texts(path: &[Edge]) -> Vec<String> {
        path.iter().map(Edge::display).collect()
    }

    #[test]
    fn xian_has_two_segmentations() {
        let g = graph("xian", GraphMode::Full);
        let segs = g.segmentations(16);
        assert_eq!(
            segs.len(),
            2,
            "xian 应有 xian 与 xi+an 两种切分: {:?}",
            segs
        );
        assert!(segs.iter().any(|p| texts(p) == vec!["xian"]));
        assert!(segs.iter().any(|p| texts(p) == vec!["xi", "an"]));
    }

    #[test]
    fn apostrophe_forces_xi_an() {
        let g = graph("xi'an", GraphMode::Full);
        let segs = g.segmentations(16);
        assert_eq!(segs.len(), 1);
        assert_eq!(texts(&segs[0]), vec!["xi", "an"]);
    }

    #[test]
    fn jianpin_zg() {
        let g = graph("zg", GraphMode::Jianpin);
        assert!(g.has_complete_path());
        let segs = g.segmentations(8);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].len(), 2);
        assert_eq!(segs[0][0].query(), SyllableQuery::Jianpin { letter: b'z' });
        assert_eq!(segs[0][1].query(), SyllableQuery::Jianpin { letter: b'g' });
    }

    #[test]
    fn jianpin_digraph_initials() {
        // zh 既可以是一个声母，也可以是 z、h 两个
        let g = graph("zhch", GraphMode::Jianpin);
        let segs = g.segmentations(16);
        let zh_ch = vec![
            SyllableQuery::Jianpin { letter: b'Z' },
            SyllableQuery::Jianpin { letter: b'C' },
        ];
        assert!(segs
            .iter()
            .any(|p| p.iter().map(|e| e.query()).collect::<Vec<_>>() == zh_ch));
        assert!(segs.iter().any(|p| p.len() == 4));
        // 隔音符隔开就不算 zh
        let g = graph("z'h", GraphMode::Jianpin);
        assert!(g.segmentations(8).iter().all(|p| p.len() == 2));
        // 隔音符单独隔出来的 zh 只当一个声母（双拼的简拼 vg -> zh'g）
        let g = graph("zh'g", GraphMode::Jianpin);
        let segs = g.segmentations(8);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0][0].query(), SyllableQuery::Jianpin { letter: b'Z' });
        let g = graph("g'sh'm", GraphMode::Jianpin);
        assert!(g.segmentations(8).iter().all(|p| p.len() == 3));
        // 混着全拼：zh + chi
        let g = graph("zhchi", GraphMode::Mixed);
        assert!(g
            .segmentations(32)
            .iter()
            .any(|p| p.len() == 2 && p[0].query() == SyllableQuery::Jianpin { letter: b'Z' }));
    }

    #[test]
    fn jianpin_vowel_initials() {
        // 安全 aq、欧洲 oz、二手车 esc：a、o、e 也是首字母，写成大写和打全了的啊、哦、饿区分开
        let query = |text: &str, mode| -> Vec<Vec<String>> {
            let segs = graph(text, mode).segmentations(64);
            segs.iter()
                .map(|p| p.iter().map(|e| e.query().display()).collect())
                .collect()
        };
        assert_eq!(query("aq", GraphMode::Jianpin), [["A", "q"]]);
        assert_eq!(query("esc", GraphMode::Jianpin), [["E", "s", "c"]]);
        assert!(!graph("zi", GraphMode::Jianpin).has_complete_path(), "没有 i 开头的音节");
        // 全拼混简拼：前一个音节打全了、或者和前一个字母拼不成音节时才算首字母
        let mixed = |text: &str, want: &[&str]| query(text, GraphMode::Mixed).iter().any(|p| p == want);
        assert!(mixed("zhuyiaq", &["zhu", "yi", "A", "q"]));
        assert!(mixed("xingqe", &["xing", "q", "E"]));
        assert!(mixed("yongzwen", &["yong", "z", "wen"]));
        assert!(!mixed("yongzwen", &["y", "O", "n", "g", "z", "wen"]), "韵母里的 o 不是首字母");
        assert!(mixed("y'ongzwen", &["y", "O", "n", "g", "z", "wen"]), "用户自己隔开的算");
    }

    #[test]
    fn tail_initials_reads_the_last_letters_as_initials() {
        // 前面打全、最后几个字母各是一个字的首字母，全拼换个切法就把它们吞了：xin xia q、bang y、bao zh、she ji fa、shi pa q
        let query = |text: &str| -> Option<Vec<Vec<String>>> {
            let g = SyllableGraph::tail_initials(&parse(text).unwrap())?;
            assert_eq!(g.mode(), GraphMode::Mixed);
            Some(
                g.segmentations(64)
                    .iter()
                    .map(|p| p.iter().map(|e| e.query().display()).collect())
                    .collect(),
            )
        };
        for (text, want, tail) in [
            ("xinxiaq", &["xin", "xi", "A", "q"][..], ["A", "q"]),
            ("bangy", &["ban", "g", "y"][..], ["g", "y"]),
            ("baozh", &["bao", "z", "h"][..], ["z", "h"]),
            ("shejifa", &["she", "ji", "f", "A"][..], ["f", "A"]),
            ("dangag", &["dang", "A", "g"][..], ["A", "g"]),
            // 最后三个字母：shi pa q 吞了「食品安全」的 p、a，jie j fa 吞了「解决方案」的 f、a
            ("shipaq", &["shi", "p", "A", "q"][..], ["A", "q"]),
            ("jiejfa", &["jie", "j", "f", "A"][..], ["f", "A"]),
            ("xiaofaq", &["xiao", "f", "A", "q"][..], ["A", "q"]),
        ] {
            let paths = query(text).unwrap();
            assert!(paths.iter().any(|p| p == want), "{text}：{paths:?}");
            assert!(paths.iter().all(|p| p[p.len() - 2..] == tail), "每条路都把最后两个字母当首字母：{text}：{paths:?}");
        }
        // 打全了的也给图（shen m E、she n m E），加不加候选由引擎比分数和词频定
        let mut shenme = query("shenme").unwrap();
        shenme.sort();
        assert_eq!(shenme, [&["she", "n", "m", "E"][..], &["shen", "m", "E"][..]]);
        // 首字母只能在后面：第一个字母总是打全的音节的开头，打全的音节也不会跟在首字母后面跑到最后两个字母上
        let nihao = query("nihao").unwrap();
        assert_eq!(nihao, [["ni", "h", "A", "O"]]);
        // 最后两个字母有一个不是首字母、前面接不上打全的音节、太短，都不给
        assert!(query("xiaoi").is_none(), "i 不是首字母");
        assert!(query("ngd").is_none(), "没有元音的 ng 不算打全的音节");
        // 加进来的只有词库里的词，超过八个字的不搜：长句打到一半不用多搜一遍
        assert!(query("wowowowowowoaq").is_some(), "六个音节加两个首字母");
        assert!(query("wowowowowowowoaq").is_none(), "七个音节加两个首字母");
        assert!(query("ab").is_none());
    }

    #[test]
    fn trailing_r_marks_erhua() {
        let g = graph("huar", GraphMode::Full);
        let segs = g.segmentations(16);
        assert!(
            segs.iter()
                .any(|p| p.len() == 1 && texts(p) == vec!["huar"]),
            "huar 应产生 hua 的儿化边: {:?}",
            segs
        );
    }

    #[test]
    fn medial_r_alone_does_not_count_as_a_full_explanation() {
        // shurfa 只有 shur'fa 切得开：r 多半是声母，得接着试简拼（#330）
        let g = graph("shurfa", GraphMode::Full);
        assert!(g.has_exact_path());
        assert!(!g.typed_in_full(false));
        assert!(g.typed_in_full(true));
        // 末尾的儿化、不靠儿化也切得开的照旧
        assert!(graph("huar", GraphMode::Full).typed_in_full(false));
        assert!(graph("shurufa", GraphMode::Full).typed_in_full(false));
        assert!(!graph("huarhao", GraphMode::Full).typed_in_full(false));
    }

    #[test]
    fn split_syllables_counts_vowels_torn_from_their_consonant() {
        let count = |text: &str| {
            let g = graph(text, GraphMode::Jianpin);
            g.split_syllables(0, g.len())
        };
        // me、ta、de、ya 本来是一个音节（怎么办、他还没、我的包、增压器）；别的 a、o、e 和前一个字母拼不成音节
        for text in ["zmeb", "tahm", "wdeb", "zyaq"] {
            assert_eq!(count(text), 1, "{text}");
        }
        for text in ["aq", "oe", "esc", "gjaq", "zy'aq"] {
            assert_eq!(count(text), 0, "{text}");
        }
        assert_eq!(count("zm'eb"), 0, "用户自己隔开的不算");
        // 按词分开数，加起来和整串一样
        let g = graph("tadeb", GraphMode::Jianpin);
        assert_eq!((g.split_syllables(0, 2), g.split_syllables(2, 5), g.split_syllables(0, 5)), (1, 1, 2));
        assert_eq!(g.split_syllables(1, 5), 2, "词从 a 开始，ta 也是拆开的");
    }

    #[test]
    fn syllables_nobody_types_do_not_count_as_a_full_explanation() {
        let full = |text: &str| {
            let options = GraphOptions {
                completion: true,
                ..GraphOptions::default()
            };
            let g = SyllableGraph::from_str(text, options).unwrap();
            (g.typed_in_full(false), g.explained_by_pinyin(false))
        };
        // 没有元音的音节：声母连着打（那个、还没、电话号码、培训工作）
        for text in ["ng", "hm", "hng", "dianhuahm", "bung", "peixungz"] {
            assert_eq!(full(text), (false, false), "{text}");
        }
        // 全是单个字母（偶尔、恩爱），末尾连着两个单独的首字母（安全、按照、注意安全），单个字母的儿化（爱人）
        for text in ["oe", "ea", "aq", "azh", "zhuyiaq", "ar"] {
            assert_eq!(full(text), (false, false), "{text}");
        }
        // 正常打的不受影响：打全了的，只差最后一个音节没打完的
        for text in ["a", "an", "haoa", "aini", "angang", "nihao", "er", "wan"] {
            assert_eq!(full(text), (true, true), "{text}");
        }
        assert!(full("haoaa").0, "前面有像样的音节，后面几个啊都算打全了");
        for text in ["zhongg", "nih", "ain", "anq", "q", "haoan", "zhuyiq"] {
            assert!(full(text).1, "{text}");
        }
    }

    #[test]
    fn completing_a_bare_initial_charges_at_most_two_letters() {
        let missing = |text: &str, start: usize, full: &str| {
            let options = GraphOptions {
                completion: true,
                ..GraphOptions::default()
            };
            let g = SyllableGraph::from_str(text, options).unwrap();
            let want = Syllable::from_text(full).unwrap();
            let edge = g.edges_from(start).iter().find(|e| {
                e.end == text.len() && matches!(e.kind, EdgeKind::Full { syllable, .. } if syllable == want)
            });
            edge.map(|e| e.completion)
        };
        // 只打了声母（fa s、bu sh）：哪个韵母都一样可能，缺得再多也只按两个算（「发生」不再比「发色」多扣 4.5）
        assert_eq!(missing("fas", 2, "se"), Some(1));
        assert_eq!(missing("fas", 2, "sheng"), Some(2));
        assert_eq!(missing("fas", 2, "shuang"), Some(2));
        assert_eq!(missing("bush", 2, "shi"), Some(1));
        assert_eq!(missing("bush", 2, "shuang"), Some(2));
        assert_eq!(missing("q", 0, "qiong"), Some(2));
        // 韵母打了一部分（zhon、jianbia、xi）：照样缺几个算几个
        assert_eq!(missing("zhon", 0, "zhong"), Some(1));
        assert_eq!(missing("jianbia", 4, "biang"), Some(2));
        assert_eq!(missing("xi", 0, "xiong"), Some(3));
        assert_eq!(missing("xia", 2, "ang"), Some(2), "a 不是声母");
    }

    #[test]
    fn apostrophe_r_marks_erhua() {
        let g = graph("hua'r", GraphMode::Full);
        let segs = g.segmentations(16);
        assert!(
            segs.iter()
                .any(|p| p.len() == 1 && texts(p) == vec!["huar"]),
            "hua'r 应产生 hua 的儿化边: {:?}",
            segs
        );
    }

    fn typo_graph(text: &str) -> SyllableGraph {
        SyllableGraph::build(
            &parse(text).unwrap(),
            GraphOptions {
                mode: GraphMode::Full,
                allow_erhua: true,
                typo: true,
                completion: false,
            },
        )
    }

    fn has_typo_path(text: &str, want: &[&str]) -> bool {
        let g = typo_graph(text);
        g.segmentations(4096).iter().any(|p| {
            let mut q = Vec::new();
            for e in p {
                e.push_queries(&mut q);
            }
            q.iter().map(|x| x.display()).collect::<Vec<_>>() == want
        })
    }

    #[test]
    fn typo_edges_cover_common_mistakes() {
        assert!(has_typo_path("nihso", &["ni", "hao"]), "相邻键替换");
        assert!(has_typo_path("zhnog", &["zhong"]), "音节内对调");
        assert!(has_typo_path("nhiao", &["ni", "hao"]), "跨音节对调");
        assert!(has_typo_path("haoo", &["hao"]), "多按");
        assert!(has_typo_path("zhng", &["zhong"]), "漏按");
    }

    #[test]
    fn typo_edges_are_off_by_default_and_marked() {
        assert!(!graph("nihso", GraphMode::Full).has_complete_path());
        let g = typo_graph("nihso");
        assert!(g.has_complete_path());
        assert!(!g.has_exact_path());
        assert!(typo_graph("nihao").has_exact_path());
    }
}
