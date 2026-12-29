# ── 构建阶段：编译前端 ────────────────────────────────────
FROM node:20-alpine AS frontend-builder

WORKDIR /app
COPY src/frontend/ ./
RUN npm ci && npm run build

# ── 运行阶段 ──────────────────────────────────────────────
FROM python:3.11-slim

WORKDIR /app

# ffmpeg 包同时提供 ffprobe（时长完整性校验依赖）
RUN apt-get update && apt-get install -y \
    ffmpeg \
 && rm -rf /var/lib/apt/lists/*

# 复制后端源码并安装
COPY pyproject.toml ./
COPY src/amdl/ ./src/amdl/
RUN pip install --no-cache-dir .

# 复制前端构建产物
COPY --from=frontend-builder /app/out/ ./src/frontend/out/

# 持久化设置与下载的依赖二进制；远程访问须设置 AMDL_API_TOKEN
ENV AMDL_DATA_DIR=/data
VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD python -c "import urllib.request; urllib.request.urlopen('http://127.0.0.1:8000/api/health', timeout=3)" || exit 1

EXPOSE 8000

CMD ["uvicorn", "amdl.server:app", "--host", "0.0.0.0", "--port", "8000"]
