//! Full-featured HTML course/section preview renderer, local HTTP review server with
//! reviewer feedback collection, and SSH/SCP publisher.
//!
//! Mirrors `tool/gui/src/backend/course_preview/*`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use turna_course_core::{iter_lesson_interactions, CourseBundle, InteractionType, Section};

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

// ---------------------------------------------------------------------------
// Reviewer Feedback Store (mirrors course_preview/store.py)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFeedbackItem {
    pub id: String,
    pub section_id: String,
    pub lesson_id: String,
    pub item_index: Option<usize>,
    pub author: String,
    pub comment: String,
    pub created_at: String,
    #[serde(default)]
    pub handled: bool,
}

pub fn load_preview_feedback(course_dir: &Path) -> Vec<PreviewFeedbackItem> {
    let path = course_dir.join(".preview_feedback.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_preview_feedback(
    course_dir: &Path,
    items: &[PreviewFeedbackItem],
) -> Result<(), String> {
    let path = course_dir.join(".preview_feedback.json");
    let text = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    fs::write(&path, text).map_err(|e| format!("保存审校反馈失败: {e}"))
}

pub fn append_preview_feedback(
    course_dir: &Path,
    section_id: String,
    lesson_id: String,
    item_index: Option<usize>,
    author: String,
    comment: String,
) -> Result<PreviewFeedbackItem, String> {
    let mut list = load_preview_feedback(course_dir);
    let item = PreviewFeedbackItem {
        id: format!("fb-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]),
        section_id,
        lesson_id,
        item_index,
        author: if author.trim().is_empty() {
            "审校者".to_string()
        } else {
            author.trim().to_string()
        },
        comment: comment.trim().to_string(),
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        handled: false,
    };
    list.push(item.clone());
    save_preview_feedback(course_dir, &list)?;
    Ok(item)
}

pub fn mark_feedback_handled(course_dir: &Path, ids: &[String]) -> Result<usize, String> {
    let mut list = load_preview_feedback(course_dir);
    let mut changed = 0usize;
    for item in &mut list {
        if ids.contains(&item.id) && !item.handled {
            item.handled = true;
            changed += 1;
        }
    }
    if changed > 0 {
        save_preview_feedback(course_dir, &list)?;
    }
    Ok(changed)
}

// ---------------------------------------------------------------------------
// Full 17-interaction + Guide + Listening + Dialogue HTML Renderer
// ---------------------------------------------------------------------------

fn format_interaction_html(it: &Value, sec_id: &str, lesson_id: &str, idx: usize, interactive_feedback: bool) -> String {
    let rt = it.get("runtimeType").and_then(Value::as_str).unwrap_or("item");
    let rt_label = InteractionType::from_str_opt(rt)
        .map(|t| t.label())
        .unwrap_or(rt);
    let prompt = it
        .get("prompt")
        .or_else(|| it.get("sentence"))
        .or_else(|| it.get("statement"))
        .or_else(|| it.get("source"))
        .or_else(|| it.get("term"))
        .or_else(|| it.get("front"))
        .or_else(|| it.get("targetText"))
        .or_else(|| it.get("wordId"))
        .and_then(Value::as_str)
        .unwrap_or("");

    // Resolve human-readable answer across all 17 interaction types
    let answer_str = match rt {
        "multipleChoice" | "listenAndPick" | "readingMcq" => {
            let opts: Vec<&str> = it
                .get("options")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let cidx = it.get("correctIndex").and_then(Value::as_u64).unwrap_or(0) as usize;
            let opt_list = opts
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    if i == cidx {
                        format!("<strong>✓ {o}</strong>")
                    } else {
                        html_escape(o)
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ");
            format!("选项: {opt_list}")
        }
        "multiSelect" => {
            let opts: Vec<&str> = it
                .get("options")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let idxs: Vec<usize> = it
                .get("correctIndices")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_u64).map(|n| n as usize).collect())
                .unwrap_or_default();
            let labels = opts
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    if idxs.contains(&i) {
                        format!("<strong>✓ {}</strong>", html_escape(o))
                    } else {
                        html_escape(o)
                    }
                })
                .collect::<Vec<_>>()
                .join(" · ");
            format!("多选: {labels}")
        }
        "reorderSentence" => {
            let correct = it
                .get("correct")
                .or_else(|| it.get("tokens"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            format!("正确语序: {}", html_escape(&correct))
        }
        "readingTrueFalse" => {
            let b = it.get("answer").and_then(Value::as_bool).unwrap_or(true);
            format!("答案: {}", if b { "正确 (True)" } else { "错误 (False)" })
        }
        _ => {
            let raw = it
                .get("answer")
                .or_else(|| it.get("expected"))
                .or_else(|| it.get("expectedAnswer"))
                .or_else(|| it.get("translation"))
                .or_else(|| it.get("back"))
                .and_then(Value::as_str)
                .unwrap_or("");
            html_escape(raw)
        }
    };

    let fb_btn = if interactive_feedback {
        format!(
            " <button class='fb-btn' onclick=\"openFeedback('{}','{}',{})\">💬 批注</button>",
            html_escape(sec_id),
            html_escape(lesson_id),
            idx
        )
    } else {
        String::new()
    };

    format!(
        "<li><span class='rt'>[{}]</span> {} <span class='ans'>{}</span>{}</li>",
        html_escape(rt_label),
        html_escape(prompt),
        answer_str,
        fb_btn
    )
}

/// Render a clean, self-contained HTML review page for a single `Section`.
pub fn render_section_preview_html(section: &Section, language: &str) -> String {
    render_section_preview_html_ext(section, language, false)
}

pub fn render_section_preview_html_ext(
    section: &Section,
    language: &str,
    interactive_feedback: bool,
) -> String {
    let mut body = String::new();
    body.push_str(&format!(
        "<h1>{} <small>({}, {})</small></h1>\n<p>{}</p>\n",
        html_escape(&section.name),
        html_escape(&section.id),
        html_escape(language),
        html_escape(&section.description),
    ));

    if section.units.is_empty() {
        body.push_str("<p class='empty'>待施工章节（暂无单元与课时）。</p>");
    }

    for u in &section.units {
        body.push_str(&format!(
            "<section class='unit'><h2>{} <small>{}</small></h2>",
            html_escape(&u.name),
            html_escape(&u.id)
        ));
        for l in &u.lessons {
            body.push_str(&format!(
                "<article class='lesson'><h3>{} <span class='badge'>{}</span> <small>{}</small></h3>",
                html_escape(&l.name),
                html_escape(l.template_type().label()),
                html_escape(&l.id)
            ));

            // Guide pages + blocks
            if let Some(pages) = l.content.get("pages").and_then(Value::as_array) {
                for (pi, p) in pages.iter().enumerate() {
                    let pt = p.get("title").and_then(Value::as_str).unwrap_or("");
                    let pb = p
                        .get("intro")
                        .or_else(|| p.get("body"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    body.push_str(&format!(
                        "<div class='passage'><strong>第 {} 页 · {}</strong><p>{}</p>",
                        pi + 1,
                        html_escape(pt),
                        html_escape(pb)
                    ));
                    if let Some(blocks) = p.get("blocks").and_then(Value::as_array) {
                        for b in blocks {
                            let bt = b.get("type").and_then(Value::as_str).unwrap_or("text");
                            let summary = b
                                .get("text")
                                .or_else(|| b.get("title"))
                                .or_else(|| b.get("prompt"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            body.push_str(&format!(
                                "<div class='block'><code>[{}]</code> {}</div>",
                                html_escape(bt),
                                html_escape(summary)
                            ));
                        }
                    }
                    body.push_str("</div>");
                }
            }

            // Reading passage
            if let Some(passage) = l.content.get("readingPassage") {
                if let Some(paras) = passage.get("paragraphs").and_then(Value::as_array) {
                    body.push_str("<div class='passage'>");
                    for p in paras.iter().filter_map(Value::as_str) {
                        body.push_str(&format!("<p>{}</p>", html_escape(p)));
                    }
                    body.push_str("</div>");
                }
            }

            // Listening phases
            if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                for (pi, ph) in phases.iter().enumerate() {
                    let pname = ph.get("name").and_then(Value::as_str).unwrap_or("听力阶段");
                    let audio = ph.get("audioAsset").and_then(Value::as_str).unwrap_or("");
                    let tr = ph.get("transcript").and_then(Value::as_str).unwrap_or("");
                    body.push_str(&format!(
                        "<div class='passage'><strong>🎧 阶段 {} · {}</strong> <code>{}</code><p>{}</p></div>",
                        pi + 1,
                        html_escape(pname),
                        html_escape(audio),
                        html_escape(tr)
                    ));
                }
            }

            // Dialogue scene
            if let Some(scene) = l.content.get("dialogueScene") {
                if let Some(turns) = scene.get("turns").and_then(Value::as_array) {
                    body.push_str("<div class='passage'>");
                    for t in turns {
                        let spk = t.get("speakerId").and_then(Value::as_str).unwrap_or("");
                        if let Some(txt) = t.get("text").and_then(Value::as_str) {
                            body.push_str(&format!(
                                "<p><strong>{}:</strong> {}</p>",
                                html_escape(spk),
                                html_escape(txt)
                            ));
                        }
                    }
                    body.push_str("</div>");
                }
            }

            let items = iter_lesson_interactions(l);
            if items.is_empty() && !l.content.contains_key("pages") {
                body.push_str("<p class='empty'>（空课时）</p>");
            } else if !items.is_empty() {
                body.push_str("<ol>");
                for (idx, it) in items.iter().enumerate() {
                    body.push_str(&format_interaction_html(
                        it,
                        &section.id,
                        &l.id,
                        idx,
                        interactive_feedback,
                    ));
                }
                body.push_str("</ol>");
            }
            body.push_str("</article>");
        }
        body.push_str("</section>");
    }

    let fb_script = if interactive_feedback {
        r#"
<div id="fb-box" style="position:fixed;bottom:16px;right:16px;background:#fff;border:1px solid #1F727E;border-radius:8px;padding:12px;box-shadow:0 4px 16px rgba(0,0,0,.15);display:none;width:320px;">
  <div style="font-weight:bold;margin-bottom:6px;">💬 提交审校批注</div>
  <div id="fb-target" style="font-size:12px;color:#555;margin-bottom:6px;"></div>
  <input id="fb-author" placeholder="审校人姓名" style="width:100%;margin-bottom:6px;padding:4px;"/>
  <textarea id="fb-comment" rows="3" placeholder="请输入修改意见..." style="width:100%;margin-bottom:6px;padding:4px;"></textarea>
  <button onclick="submitFeedback()">提交</button>
  <button onclick="document.getElementById('fb-box').style.display='none'">关闭</button>
</div>
<script>
let curFb = {};
function openFeedback(sec, les, idx){
  curFb = {section_id:sec, lesson_id:les, item_index:idx};
  document.getElementById('fb-target').innerText = sec + ' / ' + les + ' #' + (idx+1);
  document.getElementById('fb-box').style.display = 'block';
}
async function submitFeedback(){
  const payload = {...curFb, author: document.getElementById('fb-author').value, comment: document.getElementById('fb-comment').value};
  if(!payload.comment.trim()) return;
  await fetch('/api/feedback', {method:'POST', headers:{'Content-Type':'application/json'}, body: JSON.stringify(payload)});
  document.getElementById('fb-comment').value = '';
  document.getElementById('fb-box').style.display = 'none';
  alert('审校批注已提交！请在 Turna 编辑器「网页预览」窗口点击「刷新反馈」查看。');
}
</script>"#
    } else {
        ""
    };

    format!(
        "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'/>\
         <title>Turna Preview · {}</title>\
         <style>body{{font-family:system-ui,sans-serif;max-width:920px;margin:2rem auto;padding:0 1rem;line-height:1.6;}}\
         .unit{{border:1px solid #ddd;border-radius:8px;padding:1rem;margin-bottom:1.2rem;}}\
         .badge{{background:#1F727E;color:#fff;padding:2px 8px;border-radius:4px;font-size:0.8em;}}\
         .rt{{color:#555;font-family:monospace;font-size:0.9em;}}\
         .ans{{color:#1F727E;margin-left:8px;}}\
         .passage{{background:#f7f7f7;padding:0.75rem;border-radius:6px;margin:0.5rem 0;}}\
         .block{{margin:4px 0;padding-left:8px;border-left:3px solid #1F727E;}}\
         .fb-btn{{margin-left:8px;font-size:12px;cursor:pointer;}}\
         .empty{{color:#888;font-style:italic;}}</style></head><body>{body}{fb_script}</body></html>",
        html_escape(&section.name)
    )
}

/// Export static preview HTML files for the entire course into `out_dir`.
pub fn export_course_preview_site(
    bundle: &CourseBundle,
    out_dir: impl AsRef<Path>,
) -> Result<PathBuf, std::io::Error> {
    let dir = out_dir.as_ref();
    fs::create_dir_all(dir)?;
    let mut index_links = String::new();
    for sec in &bundle.sections {
        let fname = format!("{}.html", sec.id);
        let html = render_section_preview_html(sec, &bundle.index.language);
        fs::write(dir.join(&fname), html)?;
        index_links.push_str(&format!(
            "<li><a href='{}'>{}</a> <small>({})</small></li>",
            html_escape(&fname),
            html_escape(&sec.name),
            html_escape(&sec.id)
        ));
    }
    let index_html = format!(
        "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'/>\
         <title>Turna 课程预览 ({})</title></head><body>\
         <h1>Turna 课程预览 ({})</h1><ul>{index_links}</ul></body></html>",
        html_escape(&bundle.index.language),
        html_escape(&bundle.index.language)
    );
    let index_path = dir.join("index.html");
    fs::write(&index_path, index_html)?;
    Ok(index_path)
}

/// Publish a local preview directory to a remote host via `scp -r`.
pub fn publish_preview_via_scp(local_dir: &Path, ssh_target: &str) -> Result<String, String> {
    let output = Command::new("scp")
        .arg("-r")
        .arg(local_dir)
        .arg(ssh_target)
        .output()
        .map_err(|e| format!("无法调用 scp: {e}"))?;
    if output.status.success() {
        Ok(format!("已发布至 {ssh_target}"))
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

// ---------------------------------------------------------------------------
// Built-in Local Tokio HTTP Preview & Feedback Server (mirrors server.py)
// ---------------------------------------------------------------------------

pub struct LocalPreviewServerHandle {
    pub url: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LocalPreviewServerHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for LocalPreviewServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start a local interactive HTTP preview server with reviewer comment submission (`POST /api/feedback`).
pub async fn start_local_preview_server(
    bundle: CourseBundle,
    course_dir: PathBuf,
    preferred_port: u16,
) -> Result<LocalPreviewServerHandle, String> {
    let mut listener = None;
    let mut bound_port = preferred_port;
    for offset in 0..10u16 {
        let p = preferred_port.saturating_add(offset);
        if let Ok(l) = TcpListener::bind(("127.0.0.1", p)).await {
            bound_port = p;
            listener = Some(l);
            break;
        }
    }
    let listener = listener.ok_or_else(|| format!("端口 {preferred_port} 附近均被占用"))?;
    let url = format!("http://127.0.0.1:{bound_port}/");
    let (tx, mut rx) = oneshot::channel::<()>();
    let shared_bundle = Arc::new(bundle);
    let shared_dir = Arc::new(course_dir);
    let fb_lock = Arc::new(Mutex::new(()));

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut rx => break,
                res = listener.accept() => {
                    let Ok((mut stream, _)) = res else { continue; };
                    let b = shared_bundle.clone();
                    let d = shared_dir.clone();
                    let lock = fb_lock.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 65536];
                        let Ok(n) = stream.read(&mut buf).await else { return; };
                        if n == 0 { return; }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let first = req.lines().next().unwrap_or("");
                        let mut parts = first.split_whitespace();
                        let method = parts.next().unwrap_or("GET");
                        let path = parts.next().unwrap_or("/");

                        let (status, ctype, body) = if method == "POST" && path == "/api/feedback" {
                            let body_str = req.split("\r\n\r\n").nth(1).unwrap_or("").trim();
                            match serde_json::from_str::<Value>(body_str) {
                                Ok(v) => {
                                    let _g = lock.lock();
                                    let sec = v.get("section_id").and_then(Value::as_str).unwrap_or("").to_string();
                                    let les = v.get("lesson_id").and_then(Value::as_str).unwrap_or("").to_string();
                                    let idx = v.get("item_index").and_then(Value::as_u64).map(|u| u as usize);
                                    let author = v.get("author").and_then(Value::as_str).unwrap_or("").to_string();
                                    let comment = v.get("comment").and_then(Value::as_str).unwrap_or("").to_string();
                                    let _ = append_preview_feedback(&d, sec, les, idx, author, comment);
                                    ("200 OK", "application/json; charset=utf-8", "{\"ok\":true}".to_string())
                                }
                                Err(_) => ("400 Bad Request", "application/json", "{\"ok\":false}".to_string()),
                            }
                        } else if method == "GET" && path == "/api/feedback" {
                            let items = load_preview_feedback(&d);
                            let json = serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string());
                            ("200 OK", "application/json; charset=utf-8", json)
                        } else if let Some(sec_id) = path.strip_prefix("/section/") {
                            let sec_id = sec_id.trim_end_matches(".html");
                            if let Some(sec) = b.sections.iter().find(|s| s.id == sec_id) {
                                ("200 OK", "text/html; charset=utf-8", render_section_preview_html_ext(sec, &b.index.language, true))
                            } else {
                                ("404 Not Found", "text/plain; charset=utf-8", "Section not found".to_string())
                            }
                        } else {
                            let mut links = String::new();
                            for sec in &b.sections {
                                links.push_str(&format!(
                                    "<li><a href='/section/{}'>{}</a> <small>({})</small></li>",
                                    html_escape(&sec.id),
                                    html_escape(&sec.name),
                                    html_escape(&sec.id)
                                ));
                            }
                            let html = format!(
                                "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'/>\
                                 <title>Turna 本地审校预览 ({})</title></head>\
                                 <body style='font-family:system-ui,sans-serif;max-width:760px;margin:2rem auto;'>\
                                 <h1>Turna 课程本地审校预览 ({})</h1>\
                                 <p>点击章节进入审校页，每道题后可点击「💬 批注」提交审校意见。</p>\
                                 <ul>{links}</ul></body></html>",
                                html_escape(&b.index.language),
                                html_escape(&b.index.language)
                            );
                            ("200 OK", "text/html; charset=utf-8", html)
                        };

                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    });
                }
            }
        }
    });

    Ok(LocalPreviewServerHandle {
        url,
        shutdown_tx: Some(tx),
    })
}
