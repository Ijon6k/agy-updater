FROM docker.io/library/rust:bookworm

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libxkbcommon-dev \
    libwayland-dev \
    libx11-dev \
    libxcursor-dev \
    libxi-dev \
    libxrandr-dev \
    libfontconfig1-dev \
    libfreetype-dev \
    libgtk-3-dev \
    desktop-file-utils \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace
