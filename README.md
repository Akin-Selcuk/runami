# Runami Stream 🌊

![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)
![Rust](https://img.shields.io/badge/Built_with-Rust-orange?logo=rust)
![Axum](https://img.shields.io/badge/Web_Framework-Axum-red)

**Runami** is a lightweight, self-hosted anime streaming server written in Rust. It compiles into a **single binary** held together by duct tape(I'm not kidding) that serves your local video files with a modernish, responsive web interface.

## ✨ Features

* **Single Binary Deployment:** HTML, CSS, and JS are embedded directly into the executable using `rust-embed`.
* **Auto-Metadata:** Automatically fetches anime cover art from **AniList** based on folder names.
* **Custom Web Player:**
    * Gesture controls (Double tap to seek, Hold for 2x speed).
    * Keyboard shortcuts.
    * Remember playback speed.
* **Modern UI:** Dark mode interface inspired by modern streaming platforms.
* **Format Support:** Stream `.mp4`, `.mkv`, and `.webm` files directly in your browser.
* **Async/Non-Blocking:** Built on the `Tokio` runtime and `Axum` for high performance.

## 🛠️ Installation & Build

You need **Rust** installed to build Runami.

1.  **Clone the repository**
    ```bash
    git clone [https://codeberg.org/Akin-Selcuk/runami.git](https://codeberg.org/Akin-Selcuk/runami.git)
    cd runami
    ```

2.  **Build the project**
    ```bash
    cargo build --release
    ```

3.  **Locate the binary**
    The executable will be located in `./target/release/runami`.

## 🚀 Usage

Run the binary and point it to the directory containing your anime folders.

```bash
# Syntax
./runami <path_to_your_library>