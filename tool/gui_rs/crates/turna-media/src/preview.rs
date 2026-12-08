//! Static HTML course/section preview renderer and SSH publisher.
//!
//! Mirrors `tool/gui/src/backend/course_preview/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use turna_course_core::{iter_lesson_interactions, CourseBundle, Section};

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Render a clean, self-contained static HTML review page for a single `Section`.
pub fn render_section_preview_html(section: &Section, language: &str) -> String {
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
            if let Some(passage) = l.content.get("readingPassage") {
                if let Some(paras) = passage.get("paragraphs").and_then(Value::as_array) {
                    body.push_str("<div class='passage'>");
                    for p in paras.iter().filter_map(Value::as_str) {
                        body.push_str(&format!("<p>{}</p>", html_escape(p)));
                    }
                    body.push_str("</div>");
                }
            }
            let items = iter_lesson_interactions(l);
            if items.is_empty() {
                body.push_str("<p class='empty'>（空课时）</p>");
            } else {
                body.push_str("<ol>");
                for it in items {
                    let rt = it.get("runtimeType").and_then(Value::as_str).unwrap_or("item");
                    let prompt = it
                        .get("prompt")
                        .or_else(|| it.get("sentence"))
                        .or_else(|| it.get("statement"))
                        .or_else(|| it.get("source"))
                        .or_else(|| it.get("term"))
                        .or_else(|| it.get("targetText"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let ans = it
                        .get("answer")
                        .or_else(|| it.get("expected"))
                        .or_else(|| it.get("expectedAnswer"))
                        .or_else(|| it.get("translation"))
                        .map(|v| v.to_string())
                        .unwrap_or_default();
                    body.push_str(&format!(
                        "<li><code>[{}]</code> {} <span class='ans'>{}</span></li>",
                        html_escape(rt),
                        html_escape(prompt),
                        html_escape(&ans)
                    ));
                }
                body.push_str("</ol>");
            }
            body.push_str("</article>");
        }
        body.push_str("</section>");
    }

    format!(
        "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'/>\
         <title>Turna Preview · {}</title>\
         <style>body{{font-family:system-ui,sans-serif;max-width:880px;margin:2rem auto;padding:0 1rem;line-height:1.6;}}\
         .unit{{border:1px solid #ddd;border-radius:8px;padding:1rem;margin-bottom:1.2rem;}}\
         .badge{{background:#1F727E;color:#fff;padding:2px 8px;border-radius:4px;font-size:0.8em;}}\
         .ans{{color:#1F727E;font-weight:600;margin-left:8px;}}\
         .passage{{background:#f7f7f7;padding:0.75rem;border-radius:6px;margin:0.5rem 0;}}\
         .empty{{color:#888;font-style:italic;}}</style></head><body>{body}</body></html>",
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

/// Publish a local preview directory to a remote host via `scp -r` (e.g. `turna:/var/www/course-preview/`).
pub fn publish_preview_via_scp(
    local_dir: &Path,
    ssh_target: &str,
) -> Result<String, String> {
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
