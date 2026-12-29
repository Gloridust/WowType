package com.wowtype.ime.core

/**
 * 轻量级九宫格（T9）数字序列到合法汉语拼音的映射器。
 *
 * 用于九宫格模式下：
 * 1. 给左侧竖栏提供当前前缀的候选拼音音节列表（如 `64` -> `ni`, `mi`, `ng`）；
 * 2. 将当前九宫格数字串（或用户锁定的音节 + 剩余数字串）解码为最佳拼音串，交由 `WowtypeBridge` 出中文整句候选。
 */
object T9PinyinMapper {

    private val digitToChars = mapOf(
        '2' to "abc",
        '3' to "def",
        '4' to "ghi",
        '5' to "jkl",
        '6' to "mno",
        '7' to "pqrs",
        '8' to "tuv",
        '9' to "wxyz",
    )

    private val charToDigit: Map<Char, Char> = buildMap {
        for ((d, chars) in digitToChars) {
            for (c in chars) put(c, d)
        }
    }

    // 标准普通话合法拼音音节表（按常用度排序，便于九宫格首选命中高频音节）
    private val validSyllables: List<String> = listOf(
        "de", "shi", "wo", "ni", "bu", "le", "zai", "ren", "you", "ta",
        "zhe", "zhong", "da", "wei", "shang", "ge", "guo", "he", "yi", "dao",
        "shuo", "men", "shi", "hui", "ke", "yao", "jiu", "chu", "ye", "neng",
        "hao", "lai", "dui", "xia", "nian", "sheng", "zi", "zi", "zi", "zi",
        "a", "ai", "an", "ang", "ao",
        "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
        "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
        "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
        "e", "ei", "en", "eng", "er",
        "fa", "fan", "fang", "fei", "fen", "feng", "fo", "fou", "fu",
        "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
        "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
        "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
        "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
        "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
        "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
        "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nuo", "nv", "nve",
        "o", "ou",
        "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
        "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
        "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
        "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
        "ta", "tai", "tan", "tang", "tao", "te", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
        "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
        "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
        "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
        "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
    ).distinct()

    private val exactByDigits: Map<String, List<String>> = validSyllables.groupBy { toDigits(it) }

    private val prefixByDigits: Map<String, List<String>> = buildMap {
        val map = LinkedHashMap<String, MutableList<String>>()
        for (syl in validSyllables) {
            val digits = toDigits(syl)
            for (len in 1..digits.length) {
                val key = digits.substring(0, len)
                val list = map.getOrPut(key) { ArrayList() }
                val prefix = syl.substring(0, len)
                if (prefix !in list) {
                    list.add(prefix)
                }
            }
        }
        putAll(map)
    }

    fun toDigits(pinyin: String): String {
        val sb = StringBuilder(pinyin.length)
        for (c in pinyin) {
            sb.append(charToDigit[c.lowercaseChar()] ?: c)
        }
        return sb.toString()
    }

    /**
     * 为九宫格左侧音节筛选栏生成当前数字串开头可能对应的候选音节（优先完整音节，其次合法前缀）。
     */
    fun leadingSyllables(digits: String, limit: Int = 8): List<String> {
        if (digits.isEmpty()) return emptyList()
        val result = ArrayList<String>(limit)
        val maxLen = minOf(digits.length, 6)
        for (len in maxLen downTo 1) {
            val sub = digits.substring(0, len)
            val exact = exactByDigits[sub]
            if (exact != null) {
                for (s in exact) {
                    if (s !in result) {
                        result.add(s)
                        if (result.size >= limit) return result
                    }
                }
            }
        }
        // 兜底补充合法前缀（如只按了 1 个键时列出声母）
        val firstPrefix = prefixByDigits[digits.substring(0, minOf(digits.length, 2))]
        if (firstPrefix != null) {
            for (p in firstPrefix) {
                if (p !in result) {
                    result.add(p)
                    if (result.size >= limit) return result
                }
            }
        }
        return result
    }

    /**
     * 将九宫格数字序列（允许含分词符 `'`）贪心切分为最可能的拼音串，送入 `wowtype-core` 解码。
     */
    fun decodeToBestPinyin(digits: String): String {
        if (digits.isEmpty()) return ""
        val out = StringBuilder()
        var i = 0
        while (i < digits.length) {
            val ch = digits[i]
            if (ch == '\'') {
                out.append('\'')
                i++
                continue
            }
            var matched: String? = null
            var matchedLen = 0
            val maxLen = minOf(6, digits.length - i)
            for (len in maxLen downTo 1) {
                val sub = digits.substring(i, i + len)
                if ('\'' in sub) continue
                val exact = exactByDigits[sub]
                if (!exact.isNullOrEmpty()) {
                    matched = exact[0]
                    matchedLen = len
                    break
                }
            }
            if (matched != null) {
                if (out.isNotEmpty() && out.last() != '\'') {
                    // 保持纯字母连续串，交给 wowtype-core 的音节图做全局最优切分
                }
                out.append(matched)
                i += matchedLen
            } else {
                // 匹配最长合法前缀（如尚未打完最后一个音节）
                var pref: String? = null
                var prefLen = 0
                for (len in maxLen downTo 1) {
                    val sub = digits.substring(i, i + len)
                    if ('\'' in sub) continue
                    val list = prefixByDigits[sub]
                    if (!list.isNullOrEmpty()) {
                        pref = list[0]
                        prefLen = len
                        break
                    }
                }
                if (pref != null) {
                    out.append(pref)
                    i += prefLen
                } else {
                    val fallback = digitToChars[ch]?.firstOrNull() ?: ch
                    out.append(fallback)
                    i++
                }
            }
        }
        return out.toString()
    }
}
