use crate::client::PfsClient;
use pfs_common::protocol::*;
use pfs_common::types::{format_pid, Pid};

pub async fn run(
    server_addr: &str,
    proc_base: &str,
    pid: Pid,
    message: Option<String>,
    raw: bool,
    file: Option<String>,
) -> anyhow::Result<()> {
    let data = match (message, file) {
        (Some(message), None) => {
            if raw {
                message.into_bytes()
            } else {
                unescape_c_blob(&message)?
            }
        }
        (None, Some(path)) => read_payload_file(&path).await?,
        (None, None) => {
            anyhow::bail!("send requires MESSAGE or --file PATH");
        }
        (Some(_), Some(_)) => {
            anyhow::bail!("send accepts either MESSAGE or --file PATH, not both");
        }
    };
    let len = data.len();

    let req = SendRequest {
        proc_base: proc_base.to_string(),
        pid,
        data,
    };

    let mut client = PfsClient::connect(server_addr).await?;
    let resp: SendResponse = client.request(TYPE_SEND_REQ, &req).await?;

    if resp.ok {
        println!("Sent {len} byte(s) to process {}", format_pid(pid));
    } else {
        eprintln!(
            "Failed to send message to process {} (process not found or exited)",
            format_pid(pid)
        );
        std::process::exit(1);
    }

    Ok(())
}

async fn read_payload_file(path: &str) -> anyhow::Result<Vec<u8>> {
    if path == "-" {
        use tokio::io::AsyncReadExt;

        let mut data = Vec::new();
        tokio::io::stdin().read_to_end(&mut data).await?;
        Ok(data)
    } else {
        Ok(tokio::fs::read(path).await?)
    }
}

/// C-like escape expansion (default for `pfs send`): `\\`, `\n`, `\r`, `\t`, `\0`, `\xHH`, `\"`, `\'`.
fn unescape_c_blob(s: &str) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars();

    fn push_utf8(out: &mut Vec<u8>, c: char) {
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }

    while let Some(c) = chars.next() {
        if c != '\\' {
            push_utf8(&mut out, c);
            continue;
        }

        let next = match chars.next() {
            Some(n) => n,
            None => {
                anyhow::bail!(
                    "send payload ends with `\\` (escape expects a character, or use `--raw`)"
                );
            }
        };

        match next {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            '0' => out.push(0),
            '\\' => out.push(b'\\'),
            '"' => out.push(b'"'),
            '\'' => out.push(b'\''),
            'x' => {
                let hi = chars
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("`\\x` needs two hex digits"))?;
                let lo = chars
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("`\\x` needs two hex digits"))?;
                let byte = decode_hex_pair(hi, lo).ok_or_else(|| {
                    anyhow::anyhow!("invalid `\\x{}{}`: use two hex digits", hi, lo)
                })?;
                out.push(byte);
            }
            other => {
                anyhow::bail!(
                    "unknown escape `\\{}` (supported: \\\\ n r t 0 xHH \\\" \\'); use `--raw` to send a literal backslash",
                    other
                );
            }
        }
    }

    Ok(out)
}

fn decode_hex_pair(hi: char, lo: char) -> Option<u8> {
    let h = hi.to_digit(16)? as u8;
    let l = lo.to_digit(16)? as u8;
    Some(h << 4 | l)
}

#[cfg(test)]
mod tests {
    use super::unescape_c_blob;

    #[test]
    fn newlines_and_bytes() {
        assert_eq!(unescape_c_blob("a\\nb").unwrap(), b"a\nb");
        assert_eq!(unescape_c_blob("\\r\\n").unwrap(), b"\r\n");
        assert_eq!(unescape_c_blob("\\xff").unwrap(), [0xff_u8]);
        assert_eq!(unescape_c_blob("\\x00").unwrap(), [0_u8]);
        assert_eq!(unescape_c_blob("\\0z").unwrap(), [0, b'z']);
    }

    #[test]
    fn quotes_slash() {
        assert_eq!(
            unescape_c_blob("\\\"\\'\\\\").unwrap(),
            [b'"', b'\'', b'\\']
        );
    }

    #[test]
    fn rejects_bad_escape() {
        assert!(unescape_c_blob("x\\").is_err());
        assert!(unescape_c_blob("\\xz").is_err());
        assert!(unescape_c_blob("\\q").is_err());
    }
}
