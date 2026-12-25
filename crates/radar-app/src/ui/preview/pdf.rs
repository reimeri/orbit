use super::file::{Failure, Problem};
use anyhow::{Context, Result, ensure};
use iced::widget::image::Handle;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::process::Command;

async fn run(tool: &str, args: &[&str], path: &Path) -> Result<Vec<u8>> {
    let program = std::env::var_os("RADAR_PDF_TOOLS")
        .map_or_else(|| PathBuf::from(tool), |dir| PathBuf::from(dir).join(tool));
    let out = Command::new(program)
        .args(args)
        .arg(path)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .with_context(|| format!("Cannot start {tool}"))?;
    ensure!(
        out.status.success(),
        "{tool} failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(out.stdout)
}

pub async fn pages(path: &Path) -> Result<u32> {
    let info = run("pdfinfo", &[], path).await?;
    String::from_utf8_lossy(&info)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|count| count.trim().parse().ok())
        .filter(|&n| n > 0)
        .context("PDF has no readable pages")
}

pub(super) async fn render(path: PathBuf, page: u32) -> Result<Handle, Failure> {
    let error = match render_page(&path, page).await {
        Ok(page) => return Ok(page),
        Err(e) => e,
    };
    let access = tokio::task::spawn_blocking(move || radar_core::open_regular(&path)).await;
    match access {
        Ok(Err(e)) => Err(Failure::new(
            Problem::File,
            anyhow::Error::new(e).context(error),
        )),
        Ok(Ok(_)) => Err(Failure::new(Problem::Pdf, error)),
        Err(e) => Err(Failure::new(Problem::Pdf, error.context(e))),
    }
}

async fn render_page(path: &Path, page: u32) -> Result<Handle> {
    let n = page.to_string();
    let png = run(
        "pdftoppm",
        &[
            "-f",
            &n,
            "-l",
            &n,
            "-singlefile",
            "-cropbox",
            "-scale-to",
            "1600",
            "-png",
        ],
        path,
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        let rgba = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .context("Cannot read the rendered PDF page")?
            .into_rgba8();
        Ok(Handle::from_rgba(
            rgba.width(),
            rgba.height(),
            rgba.into_raw(),
        ))
    })
    .await?
}
