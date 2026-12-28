//! 移动端 26 键触控空间纠错概率模型。
//!
//! 根据触控落点 `(x, y)` 到各键中心的二维高斯距离，输出主命中字母与最多 4 个
//! 邻近候选字母及其相对负对数概率代价（`alt_cost >= 0`），用于连续空间纠错。

/// 单次触控按键的空间纠错候选上限（与 ABI 1.21 `WowtypeTouchKey.alt_chars[4]` 对齐）。
pub const MAX_TOUCH_ALTS: usize = 4;

/// 默认高斯分布标准差（单位：键距）。
pub const DEFAULT_TOUCH_SIGMA: f32 = 0.55;

/// 归一化 26 键 QWERTY 布局键中心坐标（以键宽为 1.0，行高为 1.0）。
pub const QWERTY_KEY_CENTERS: [(u8, f32, f32); 26] = [
    // 第一行：q w e r t y u i o p
    (b'q', 0.5, 0.5),
    (b'w', 1.5, 0.5),
    (b'e', 2.5, 0.5),
    (b'r', 3.5, 0.5),
    (b't', 4.5, 0.5),
    (b'y', 5.5, 0.5),
    (b'u', 6.5, 0.5),
    (b'i', 7.5, 0.5),
    (b'o', 8.5, 0.5),
    (b'p', 9.5, 0.5),
    // 第二行：a s d f g h j k l（相对第一行右偏 0.5 键距）
    (b'a', 1.0, 1.5),
    (b's', 2.0, 1.5),
    (b'd', 3.0, 1.5),
    (b'f', 4.0, 1.5),
    (b'g', 5.0, 1.5),
    (b'h', 6.0, 1.5),
    (b'j', 7.0, 1.5),
    (b'k', 8.0, 1.5),
    (b'l', 9.0, 1.5),
    // 第三行：z x c v b n m（相对第一行右偏 1.5 键距）
    (b'z', 2.0, 2.5),
    (b'x', 3.0, 2.5),
    (b'c', 4.0, 2.5),
    (b'v', 5.0, 2.5),
    (b'b', 6.0, 2.5),
    (b'n', 7.0, 2.5),
    (b'm', 8.0, 2.5),
];

/// 单次触控按键及其空间概率备选列表。
#[derive(Clone, Debug, PartialEq)]
pub struct TouchKey {
    /// 主命中字母（ASCII 小写 `'a'..='z'`）。
    pub primary_char: u8,
    /// 备选字母及相对主按键的负对数概率代价（`>= 0.0`，按代价升序排列，最多 4 个）。
    pub alts: Vec<(u8, f32)>,
}

impl TouchKey {
    /// 构造无备选字母的精确按键（实体键盘输入或关闭空间纠错时使用）。
    pub fn exact(ch: u8) -> Self {
        Self {
            primary_char: ch.to_ascii_lowercase(),
            alts: Vec::new(),
        }
    }

    /// 返回主按键与所有备选字母（主按键代价为 `0.0`）。
    pub fn candidates(&self) -> Vec<(u8, f32)> {
        let mut out = Vec::with_capacity(1 + self.alts.len());
        out.push((self.primary_char, 0.0));
        out.extend_from_slice(&self.alts);
        out
    }
}

/// 返回指定小写字母在归一化 QWERTY 布局下的中心坐标。
pub fn qwerty_key_center(ch: u8) -> Option<(f32, f32)> {
    let lower = ch.to_ascii_lowercase();
    QWERTY_KEY_CENTERS
        .iter()
        .find(|(k, _, _)| *k == lower)
        .map(|(_, x, y)| (*x, *y))
}

/// 根据归一化触控坐标 `(x, y)` 和标准差 `sigma`，生成主按键及最多 4 个邻近备选。
///
/// 相对负对数概率代价公式：
/// `cost(k) = (d_k^2 - d_primary^2) / (2 * sigma^2)`。
pub fn touch_key_from_coords(x: f32, y: f32, sigma: f32) -> TouchKey {
    let sigma = if sigma.is_finite() && sigma > 0.05 {
        sigma
    } else {
        DEFAULT_TOUCH_SIGMA
    };
    let inv_two_var = 1.0 / (2.0 * sigma * sigma);

    let mut ranked: Vec<(u8, f32)> = QWERTY_KEY_CENTERS
        .iter()
        .map(|&(ch, kx, ky)| {
            let dx = x - kx;
            let dy = y - ky;
            (ch, dx * dx + dy * dy)
        })
        .collect();
    ranked.sort_by(|a, b| a.1.total_cmp(&b.1));

    let (primary_char, primary_d2) = ranked[0];
    let alts = ranked[1..]
        .iter()
        .take(MAX_TOUCH_ALTS)
        .map(|&(ch, d2)| (ch, ((d2 - primary_d2) * inv_two_var).max(0.0)))
        .collect();

    TouchKey { primary_char, alts }
}

/// 将一串触控按键展开为最多 `max_paths` 条高概率字母串及累计空间代价（束搜索剪枝）。
pub fn expand_touch_paths(keys: &[TouchKey], max_paths: usize) -> Vec<(String, f32)> {
    if keys.is_empty() || max_paths == 0 {
        return Vec::new();
    }
    let mut beam: Vec<(String, f32)> = vec![(String::with_capacity(keys.len()), 0.0)];

    for key in keys {
        let opts = key.candidates();
        let mut next: Vec<(String, f32)> = Vec::with_capacity(beam.len() * opts.len());
        for (prefix, cost) in &beam {
            for &(ch, step_cost) in &opts {
                let mut s = String::with_capacity(prefix.len() + 1);
                s.push_str(prefix);
                s.push(ch as char);
                next.push((s, cost + step_cost));
            }
        }
        next.sort_by(|a, b| a.1.total_cmp(&b.1));
        next.truncate(max_paths);
        beam = next;
    }

    beam
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_center_hit_prefers_target_key_with_zero_cost() {
        let (x, y) = qwerty_key_center(b'g').unwrap();
        let key = touch_key_from_coords(x, y, DEFAULT_TOUCH_SIGMA);
        assert_eq!(key.primary_char, b'g');
        assert_eq!(key.alts.len(), MAX_TOUCH_ALTS);
        assert!(key.alts.iter().all(|(_, cost)| *cost > 0.0));
        let candidates = key.candidates();
        assert_eq!(candidates[0], (b'g', 0.0));
    }

    #[test]
    fn off_center_hit_orders_closer_neighbor_cheaper() {
        // 偏向 'g' 与 'h' 之间且更靠近 'g'
        let key = touch_key_from_coords(5.35, 1.5, DEFAULT_TOUCH_SIGMA);
        assert_eq!(key.primary_char, b'g');
        assert_eq!(key.alts[0].0, b'h');
        assert!(key.alts[0].1 < key.alts[1].1);
    }

    #[test]
    fn expand_touch_paths_respects_limit_and_cost_order() {
        let keys = vec![
            touch_key_from_coords(7.1, 1.5, DEFAULT_TOUCH_SIGMA), // j / h / k
            TouchKey::exact(b'i'),
        ];
        let paths = expand_touch_paths(&keys, 4);
        assert_eq!(paths.len(), 4);
        assert_eq!(paths[0].1, 0.0);
        for w in paths.windows(2) {
            assert!(w[0].1 <= w[1].1);
        }
    }
}
