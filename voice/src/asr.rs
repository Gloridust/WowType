//! 识别渠道抽象。
//!
//! 一个渠道可以是云端流式（WebSocket/HTTP）也可以是本地引擎（sherpa-onnx、
//! whisper.cpp 等）。上层只关心：喂音频、取中间结果、取最终结果。

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// 一次识别结果
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    pub channel: String,
    pub text: String,
    pub latency_ms: u64,
    pub is_final: bool,
}

pub trait AsrChannel: Send {
    fn name(&self) -> &str;
    /// 喂入 16kHz 单声道 PCM
    fn feed(&mut self, pcm: &[i16]);
    /// 当前中间结果（边说边出字）
    fn partial(&self) -> Option<&str> {
        None
    }
    /// 结束并取最终结果
    fn finish(&mut self) -> Option<String>;
}

/// 多渠道并跑：任一渠道出最终结果即可参与候选
pub struct MultiChannel {
    channels: Vec<Box<dyn AsrChannel>>,
}

impl MultiChannel {
    pub fn new(channels: Vec<Box<dyn AsrChannel>>) -> Self {
        Self { channels }
    }

    pub fn feed(&mut self, pcm: &[i16]) {
        for c in &mut self.channels {
            c.feed(pcm);
        }
    }

    pub fn partials(&self) -> Vec<(&str, &str)> {
        self.channels
            .iter()
            .filter_map(|c| c.partial().map(|p| (c.name(), p)))
            .collect()
    }

    pub fn finish(&mut self) -> Vec<Transcript> {
        let mut out = Vec::new();
        for c in &mut self.channels {
            if let Some(text) = c.finish() {
                if !text.is_empty() {
                    out.push(Transcript {
                        channel: c.name().to_string(),
                        text,
                        latency_ms: 0,
                        is_final: true,
                    });
                }
            }
        }
        out
    }
}

/// 测试/占位用渠道：把收到的音频长度当作「识别结果」
#[derive(Debug, Default)]
pub struct MockChannel {
    name: String,
    samples: usize,
}

impl MockChannel {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            samples: 0,
        }
    }
}

impl AsrChannel for MockChannel {
    fn name(&self) -> &str {
        &self.name
    }
    fn feed(&mut self, pcm: &[i16]) {
        self.samples += pcm.len();
    }
    fn finish(&mut self) -> Option<String> {
        Some(format!("{}:{}", self.name, self.samples))
    }
}

/// 外部命令式识别渠道：把整段音频写成 WAV，交给命令行识别器，读 stdout。
///
/// 这样在 Linux 上不用编译任何原生绑定就能接 whisper.cpp / sherpa-onnx：
///
/// ```text
/// whisper-cli -m ggml-large-v3-turbo.bin -l zh -nt -f
/// sherpa-onnx-offline --tokens=... --paraformer=... --wav=
/// ```
///
/// 命令末尾会自动追加 WAV 路径。
pub struct ProcessChannel {
    name: String,
    program: Vec<String>,
    pcm: Vec<i16>,
}

/// 把命令行拆成参数，支持单/双引号和反斜杠转义。
///
/// 不能直接用 split_whitespace：模型路径里常有空格（如
/// "/home/me/My Models/ggml.bin"，按空格切会把它拆坏。
fn split_command(cmdline: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = cmdline.chars();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else if ch == '\\' && q == '"' {
                    cur.push(chars.next().context("识别命令的转义不完整")?);
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    has_token = true;
                }
                c if c.is_whitespace() => {
                    if has_token || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        has_token = false;
                    }
                }
                '\\' => {
                    cur.push(chars.next().context("识别命令的转义不完整")?);
                    has_token = true;
                }
                c => {
                    cur.push(c);
                    has_token = true;
                }
            },
        }
    }
    if quote.is_some() {
        bail!("识别命令的引号没有闭合");
    }
    if has_token || !cur.is_empty() {
        out.push(cur);
    }
    Ok(out)
}

/// 命令行里可以用 \`{wav}\` 指定音频路径的位置；没写的话就追加到末尾。
pub const WAV_PLACEHOLDER: &str = "{wav}";
const MAX_TEXT_BYTES: u64 = 64 * 1024;

impl ProcessChannel {
    pub fn new(name: impl Into<String>, program: Vec<String>) -> Self {
        Self {
            name: name.into(),
            program,
            pcm: Vec::new(),
        }
    }

    pub fn from_command_line(name: impl Into<String>, cmdline: &str) -> Self {
        Self::new(name, split_command(cmdline).unwrap_or_default())
    }

    pub fn sample_count(&self) -> usize {
        self.pcm.len()
    }

    fn command(&self, wav_path: &Path) -> Result<Command> {
        let (program, args) = self.program.split_first().context("没有填写识别命令")?;
        let mut command = Command::new(program);
        let mut replaced = false;
        for arg in args {
            if arg.contains(WAV_PLACEHOLDER) {
                let path = wav_path.to_str().context("WAV 路径不是 UTF-8")?;
                command.arg(arg.replace(WAV_PLACEHOLDER, path));
                replaced = true;
            } else {
                command.arg(arg);
            }
        }
        if !replaced {
            command.arg(wav_path);
        }
        Ok(command)
    }

    fn wav_file(pcm: &[i16]) -> Result<tempfile::NamedTempFile> {
        let mut wav = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile()
            .context("创建临时录音文件失败")?;
        crate::wav::write_wav_to(wav.as_file_mut(), pcm).context("写入临时录音文件失败")?;
        Ok(wav)
    }

    /// 从设置启动的命令只从 stdout 取文本，诊断信息不应上屏。
    pub fn transcribe(
        cmdline: &str,
        pcm: &[i16],
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<String> {
        if pcm.is_empty() || cancelled() {
            return Ok(String::new());
        }
        let channel = Self::new("external", split_command(cmdline)?);
        let wav = Self::wav_file(pcm)?;
        let mut stdout = tempfile::tempfile().context("创建临时识别结果文件失败")?;
        let mut command = channel.command(wav.path())?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // 取消时也要停掉包装脚本调用的识别器。
            command.process_group(0);
        }
        if cancelled() {
            return Ok(String::new());
        }
        let mut child = command
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(Stdio::null())
            .spawn()
            .context("启动识别命令失败，请检查程序路径和参数")?;
        let Some(status) = wait_for_command(&mut child, &stdout, timeout, cancelled)? else {
            return Ok(String::new());
        };
        if !status.success() {
            bail!("识别命令执行失败（{status}）");
        }
        stdout.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::new();
        stdout.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_TEXT_BYTES {
            bail!("识别命令返回的文本过长");
        }
        Ok(String::from_utf8(bytes)
            .context("识别结果不是有效的 UTF-8 文本")?
            .trim()
            .to_owned())
    }
}

fn wait_for_command(
    child: &mut Child,
    stdout: &File,
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().context("等待识别命令失败")? {
            return Ok(Some(status));
        }
        if cancelled() {
            stop_command(child);
            return Ok(None);
        }
        match stdout.metadata() {
            Ok(meta) if meta.len() <= MAX_TEXT_BYTES => {}
            Ok(_) => {
                stop_command(child);
                bail!("识别命令返回的文本过长");
            }
            Err(error) => {
                stop_command(child);
                return Err(error).context("读取识别结果文件失败");
            }
        }
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            stop_command(child);
            bail!("识别命令运行超时");
        }
        std::thread::sleep(left.min(Duration::from_millis(25)));
    }
}

fn stop_command(child: &mut Child) {
    #[cfg(unix)]
    // 进程组由启动时创建，组 ID 是尚未回收的子进程 PID。
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 去掉识别器常见的标记，如 [BLANK_AUDIO]、(音乐)、<|nospeech|>。
fn clean_transcript(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0i32;
    for ch in text.chars() {
        match ch {
            '[' | '(' | '<' => depth += 1,
            ']' | ')' | '>' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

impl AsrChannel for ProcessChannel {
    fn name(&self) -> &str {
        &self.name
    }

    fn feed(&mut self, pcm: &[i16]) {
        self.pcm.extend_from_slice(pcm);
    }

    fn finish(&mut self) -> Option<String> {
        if self.pcm.is_empty() || self.program.is_empty() {
            return None;
        }
        let wav = Self::wav_file(&self.pcm).ok()?;
        let output = self.command(wav.path()).ok()?.output();
        self.pcm.clear();
        let output = output.ok()?;
        if !output.status.success() {
            return None;
        }
        let mut text = clean_transcript(&String::from_utf8_lossy(&output.stdout));
        if text.is_empty() {
            // 有些识别器把结果打到 stderr
            text = clean_transcript(&String::from_utf8_lossy(&output.stderr));
        }
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_channel_runs_command() {
        // sh -c 'echo 你好'：WAV 路径会作为 $0 被忽略
        let mut ch =
            ProcessChannel::new("echo", vec!["sh".into(), "-c".into(), "echo 你好".into()]);
        ch.feed(&[1i16; 320]);
        let text = ch.finish().expect("应当有结果");
        assert_eq!(text, "你好");
    }

    #[test]
    fn split_command_handles_quotes() {
        assert_eq!(
            split_command(r#"sh -c "echo 你好 世界""#).unwrap(),
            vec!["sh", "-c", "echo 你好 世界"]
        );
        assert_eq!(
            split_command("whisper-cli -m '/tmp/My Models/ggml.bin' -l zh").unwrap(),
            vec!["whisper-cli", "-m", "/tmp/My Models/ggml.bin", "-l", "zh"]
        );
        assert!(split_command("whisper-cli -m '模型").is_err());
    }

    #[test]
    fn wav_placeholder_is_substituted() {
        // 识别器需要 --wav=路径 这种形式时，用占位符指定位置
        let mut ch =
            ProcessChannel::from_command_line("probe", r#"sh -c "test -f {wav} && echo ok""#);
        ch.feed(&[1i16; 160]);
        assert_eq!(ch.finish().as_deref(), Some("ok"));
    }

    #[test]
    fn falls_back_to_stderr() {
        let mut ch = ProcessChannel::new(
            "err",
            vec!["sh".into(), "-c".into(), "echo 你好 1>&2".into()],
        );
        ch.feed(&[1i16; 160]);
        assert_eq!(ch.finish().as_deref(), Some("你好"));
    }

    #[test]
    fn clean_strips_tags() {
        assert_eq!(clean_transcript("[BLANK_AUDIO]你好(音乐)"), "你好");
    }

    #[cfg(unix)]
    #[test]
    fn external_command_uses_private_wav_and_only_stdout() {
        use std::os::unix::fs::PermissionsExt;

        let pcm = [1; 320];
        let wav = ProcessChannel::wav_file(&pcm).unwrap();
        assert_eq!(
            wav.as_file().metadata().unwrap().permissions().mode() & 0o077,
            0
        );
        assert_eq!(crate::wav::read_wav(wav.path()).unwrap().2, pcm);

        let run =
            |command| ProcessChannel::transcribe(command, &pcm, Duration::from_secs(5), || false);
        let text = run(
            r#"sh -c 'test -s "$1" && printf "中文 (Codex)"; echo diagnostic >&2' probe {wav}"#,
        )
        .unwrap();
        assert_eq!(text, "中文 (Codex)");
        assert_eq!(run(r#"sh -c 'echo diagnostic >&2'"#).unwrap(), "");
        assert!(run(r#"sh -c 'echo diagnostic >&2; exit 2'"#).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn external_command_times_out() {
        let error = ProcessChannel::transcribe(
            r#"sh -c 'exec sleep 10'"#,
            &[1; 320],
            Duration::from_millis(50),
            || false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("超时"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn external_command_rejects_oversized_output_while_running() {
        let error = ProcessChannel::transcribe(
            r#"sh -c 'head -c 65537 /dev/zero; exec sleep 10'"#,
            &[1; 320],
            Duration::from_secs(5),
            || false,
        )
        .unwrap_err();
        assert!(error.to_string().contains("文本过长"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn external_command_discards_cancelled_result() {
        let start = Instant::now();
        let text = ProcessChannel::transcribe(
            r#"sh -c 'exec sleep 10'"#,
            &[1; 320],
            Duration::from_secs(5),
            || start.elapsed() >= Duration::from_millis(50),
        )
        .unwrap();
        assert!(text.is_empty());
    }

    #[test]
    fn multi_channel_collects_results() {
        let mut m = MultiChannel::new(vec![
            Box::new(MockChannel::new("a")),
            Box::new(MockChannel::new("b")),
        ]);
        m.feed(&[0i16; 320]);
        m.feed(&[0i16; 320]);
        let out = m.finish();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].text, "a:640");
        assert_eq!(out[1].text, "b:640");
    }
}
