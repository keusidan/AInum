//! `/copy`: the last reply, or one of its code blocks, to the clipboard through the terminal (`OSC 52`),
//! so it works over SSH and without a clipboard program. Terminals that do not take `OSC 52` ignore it.

use base64::Engine;

/// The fenced code blocks of [markdown], their contents without the fences, in order.
pub fn code_blocks(markdown: &str) -> Vec<String> {
    let mut out = vec![];
    let mut open: Option<(String, Vec<&str>)> = None;
    for line in markdown.lines() {
        let t = line.trim_start();
        match &mut open {
            None => {
                let fence: String = t.chars().take_while(|c| *c == '`' || *c == '~').collect();
                if fence.len() >= 3 && fence.chars().all(|c| c == fence.chars().next().unwrap_or('`')) {
                    open = Some((fence, vec![]));
                }
            }
            Some((fence, body)) => {
                if t.starts_with(fence.as_str()) && t.trim().chars().all(|c| c == fence.chars().next().unwrap_or('`')) {
                    out.push(body.join("\n"));
                    open = None;
                } else {
                    body.push(line);
                }
            }
        }
    }
    // a block the reply never closed (it was cut off) still counts
    if let Some((_, body)) = open {
        out.push(body.join("\n"));
    }
    out
}

/// What `/copy [arg]` copies from [reply]: the whole reply (no argument), or code block n (from 1);
/// with what to tell the user, or why nothing is copied.
pub fn pick(reply: &str, arg: &str) -> Result<(String, String), String> {
    let arg = arg.trim();
    if reply.trim().is_empty() {
        return Err("There is no reply to copy yet".into());
    }
    if arg.is_empty() {
        return Ok((reply.to_string(), format!("Copied the last reply ({} characters)", reply.chars().count())));
    }
    let n: usize = arg.parse().map_err(|_| "Use /copy for the last reply, or /copy <n> for its nth code block".to_string())?;
    let blocks = code_blocks(reply);
    match n.checked_sub(1).and_then(|i| blocks.get(i)) {
        Some(b) => Ok((b.clone(), format!("Copied code block {n} of {} ({} lines)", blocks.len(), b.lines().count()))),
        None if blocks.is_empty() => Err("The last reply has no code block".into()),
        None => Err(format!("The last reply has {} code block(s)", blocks.len())),
    }
}

/// The sequence that puts [text] on the clipboard.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64::engine::general_purpose::STANDARD.encode(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_blocks_are_found_with_their_fences_left_out() {
        let md = "Here:\n```rust\nfn a() {}\n```\ntext\n````md\n```inner```\n````\n```\nopen";
        assert_eq!(code_blocks(md), vec!["fn a() {}", "```inner```", "open"]);
        assert!(code_blocks("no code").is_empty());
    }

    #[test]
    fn copy_takes_the_reply_or_its_nth_block() {
        let reply = "Use this:\n```sh\nls -la\n```\nand\n```py\nprint(1)\n```";
        assert_eq!(pick(reply, "").unwrap().0, reply);
        let (text, said) = pick(reply, "2").unwrap();
        assert_eq!(text, "print(1)");
        assert_eq!(said, "Copied code block 2 of 2 (1 lines)");
        assert_eq!(pick(reply, "3").unwrap_err(), "The last reply has 2 code block(s)");
        assert!(pick(reply, "x").is_err());
        assert!(pick("plain", "1").unwrap_err().contains("no code block"));
        assert!(pick("  ", "").is_err());
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
    }
}
