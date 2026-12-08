//! 执行固定工具。超时覆盖输入、输出和等待，超过输出上限时终止进程。

use std::{io, process::Stdio, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};

const TIMEOUT: Duration = Duration::from_secs(8);
const OUTPUT_LIMIT: usize = 64 * 1024;

pub(crate) struct CommandOutput {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) async fn run_command(
    program: &str,
    args: &[&str],
    input: Option<&str>,
) -> Result<CommandOutput, String> {
    run_command_limited(program, args, input, TIMEOUT, OUTPUT_LIMIT).await
}

/// 与 [`run_command`] 相同，但允许调用方指定超时与输出上限（例如 nftables 规则集）。
pub(crate) async fn run_command_limited(
    program: &str,
    args: &[&str],
    input: Option<&str>,
    timeout: Duration,
    output_limit: usize,
) -> Result<CommandOutput, String> {
    let output = tokio::time::timeout(timeout, async {
        let mut child = Command::new(program)
            .args(args)
            .env_clear()
            .envs([("LC_ALL", "C"), ("PATH", "/usr/bin")])
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("缺少标准输出"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| io::Error::other("缺少标准错误输出"))?;
        let send_input = async move {
            if let Some(input) = input {
                let mut stdin = stdin.ok_or_else(|| io::Error::other("缺少标准输入"))?;
                stdin.write_all(input.as_bytes()).await?;
            }
            Ok(())
        };
        let (status, stdout, stderr, ()) = tokio::try_join!(
            child.wait(),
            read_limited(stdout, output_limit),
            read_limited(stderr, output_limit),
            send_input
        )?;
        Ok::<_, io::Error>(CommandOutput {
            success: status.success(),
            stdout,
            stderr,
        })
    })
    .await;
    output
        .map_err(|_| format!("{program} 执行超时"))?
        .map_err(|error| format!("{program} 执行失败：{error}"))
}

async fn read_limited(stream: impl AsyncRead + Unpin, output_limit: usize) -> io::Result<String> {
    let mut bytes = Vec::new();
    stream
        .take((output_limit + 1) as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > output_limit {
        return Err(io::Error::other(format!(
            "工具输出超过 {} KiB",
            output_limit / 1024
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_output_larger_than_the_read_limit() {
        let data = vec![b'a'; OUTPUT_LIMIT + 1];
        assert!(read_limited(data.as_slice(), OUTPUT_LIMIT).await.is_err());
        assert_eq!(
            read_limited(&data[..32], OUTPUT_LIMIT)
                .await
                .expect("读取输出")
                .len(),
            32
        );
        assert!(
            read_limited(&data[..64], 32).await.is_err(),
            "自定义上限同样生效"
        );
    }
}
