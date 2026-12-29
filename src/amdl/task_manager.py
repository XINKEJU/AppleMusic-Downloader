"""Task queue manager — manages download task queue, execution, and WebSocket progress push.

Architecture:
  POST /api/tasks → queue → worker thread → download_urls(progress_callback)
                                                      │
                                                      ▼
                                              asyncio.run_coroutine_threadsafe()
                                                      │
                                                      ▼
                                              WebSocket.send_json() → Flutter
"""

from __future__ import annotations

import atexit
import asyncio
import logging
import threading
import uuid
from collections import deque
from datetime import datetime, timezone
from enum import Enum
from pathlib import Path
from typing import TYPE_CHECKING
from fastapi import WebSocket

if TYPE_CHECKING:
    from amdl.core_downloader import PlaylistParseProgress

# Lazy import: core_downloader does a Python version guard at import time.
try:
    from amdl.core_downloader import _download_urls_async, run_download as _run_download
except Exception as _import_err:
    _download_urls_async = _import_err  # type: ignore[assignment]
    _run_download = _import_err  # type: ignore[assignment]

# ── Global singleton ─────────────────────────────────────────
_task_manager: TaskManager | None = None


def _resolve_task_path(
    key: str,
    val: str | Path,
    data_dir: Path,
    home: Path | None = None,
) -> Path:
    """Resolve a user-supplied path safely, independent of the process cwd.

    A packaged macOS .app starts with cwd="/" (read-only). Calling
    ``Path("./Apple Music").resolve()`` in that context yields
    ``/Apple Music`` and fails with EROFS. Relative paths that do not exist
    yet must therefore be anchored to a writable user directory instead.
    """
    p = Path(val)
    if p.is_absolute():
        return p
    if p.exists():
        return p.resolve()
    data_candidate = (data_dir / p).resolve()
    if data_candidate.exists():
        return data_candidate
    if key == "temp_path":
        return data_candidate
    if key == "cookies_path":
        # Packaged apps start with cwd="/"; a relative cookies filename stored
        # next to settings must resolve against DATA_DIR, not cwd.
        return data_candidate
    if key == "output_path":
        return ((home or Path.home()) / "Music" / p).resolve()
    return p.resolve()


def get_task_manager() -> TaskManager:
    """Get the global TaskManager singleton."""
    global _task_manager
    if _task_manager is None:
        _task_manager = TaskManager()
    return _task_manager


def _atexit_cleanup() -> None:
    """Ensure worker task is cancelled on interpreter shutdown."""
    tm = _task_manager
    if tm and tm._worker_task and not tm._worker_task.done():
        try:
            tm._worker_task.cancel()
        except Exception:
            pass


# ── Task status enum ─────────────────────────────────────────

class TaskStatus(str, Enum):
    PENDING = "pending"
    RUNNING = "running"
    COMPLETED = "completed"
    FAILED = "failed"
    CANCELLED = "cancelled"


# ── A single download task ───────────────────────────────────

class DownloadTask:
    """Represents a single download task."""

    def __init__(self, task_id: str, kwargs: dict, options=None):
        self.id = task_id
        self.kwargs = kwargs  # serializable option snapshot
        self.options = options  # DownloadOptions instance (single source of truth)
        self.status = TaskStatus.PENDING
        self.progress: tuple[int, int] = (0, 0)  # (completed, total)
        self.parsing: PlaylistParseProgress | None = None
        self.error_count: int = 0
        self.message: str = ""
        self.logs: deque[str] = deque(maxlen=2000)
        self._logs_lock = threading.Lock()
        self.created_at: str = datetime.now(timezone.utc).isoformat()
        self.updated_at: str = self.created_at
        self.cancelled: bool = False
        self.websockets: list[WebSocket] = []  # WebSocket clients subscribed to this task
        self._future: asyncio.Task | None = None
        self._cancel_event: threading.Event | None = None

    def append_log(self, msg: str) -> None:
        """Thread-safe log append with bounded memory."""
        with self._logs_lock:
            self.logs.append(msg)

    def get_logs(self) -> list[str]:
        """Thread-safe log read."""
        with self._logs_lock:
            return list(self.logs)

    def to_dict(self, include_logs: bool = True) -> dict:
        completed, total = self.progress
        return {
            "id": self.id,
            "status": self.status.value,
            "progress": {
                "completed": completed,
                "total": total,
                "percent": round(completed / total * 100, 1) if total > 0 else 0,
            },
            "parsing": self.parsing,
            "error_count": self.error_count,
            "message": self.message,
            "logs": self.get_logs() if include_logs else [],
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "urls": self.kwargs.get("urls", []),
        }


# ── Task queue manager ───────────────────────────────────────

class TaskManager:
    """Manages the download task queue, executes tasks sequentially, and pushes progress via WebSocket."""

    def __init__(self, max_concurrent: int = 1):
        self._tasks: dict[str, DownloadTask] = {}
        # asyncio primitives are lazily created in start() — NOT here —
        # to avoid "cannot create weak reference to 'NoneType' object"
        # when __init__ runs outside an active event loop.
        self._queue: asyncio.Queue[str] | None = None
        self._semaphore: asyncio.Semaphore | None = None
        self._worker_task: asyncio.Task | None = None
        self._lock = threading.Lock()
        self._max_concurrent = max_concurrent

    # ── Lifecycle ────────────────────────────────────────

    def start(self) -> None:
        """Start the background worker. Call on FastAPI startup."""
        try:
            loop = asyncio.get_running_loop()
        except RuntimeError:
            try:
                loop = asyncio.get_event_loop()
            except RuntimeError:
                loop = asyncio.new_event_loop()
                asyncio.set_event_loop(loop)
        # Create asyncio objects HERE (inside the running loop) so that
        # internal weakrefs to the loop are always valid.
        self._queue = asyncio.Queue()
        self._semaphore = asyncio.Semaphore(self._max_concurrent)
        self._worker_task = loop.create_task(self._worker_loop())
        atexit.register(_atexit_cleanup)

    async def stop(self) -> None:
        """Stop the background worker. Call on FastAPI shutdown."""
        if self._worker_task:
            self._worker_task.cancel()
            try:
                await self._worker_task
            except asyncio.CancelledError:
                pass
        for task in self._tasks.values():
            for ws in task.websockets:
                try:
                    await ws.close()
                except Exception:
                    pass
            task.websockets.clear()

    # ── Task submission ──────────────────────────────────

    async def submit(self, kwargs: dict) -> str:
        """Submit a download task and return the task_id."""
        if self._queue is None:
            self.start()
        from amdl.options import DownloadOptions
        options = kwargs if isinstance(kwargs, DownloadOptions) else DownloadOptions.model_validate(kwargs)
        task_id = str(uuid.uuid4())
        task = DownloadTask(task_id, options.model_dump(), options)
        with self._lock:
            self._tasks[task_id] = task
            finished = [
                (t.created_at, tid)
                for tid, t in self._tasks.items()
                if t.status in (TaskStatus.COMPLETED, TaskStatus.FAILED, TaskStatus.CANCELLED)
            ]
            # Keep only the 50 most recent finished tasks to bound memory.
            for _, old_id in sorted(finished)[:-50]:
                self._tasks.pop(old_id, None)
        await self._queue.put(task_id)
        return task_id

    # ── Task queries ─────────────────────────────────────

    def get_task(self, task_id: str) -> DownloadTask | None:
        with self._lock:
            return self._tasks.get(task_id)

    def list_tasks(self) -> list[DownloadTask]:
        with self._lock:
            return sorted(
                self._tasks.values(),
                key=lambda t: t.created_at,
                reverse=True,
            )

    # ── Task cancellation & cleanup ──────────────────────

    async def cancel_task(self, task_id: str) -> bool:
        """Cancel a task. PENDING tasks are cancelled immediately; RUNNING tasks are marked for cancellation."""
        task = self.get_task(task_id)
        if not task:
            return False
        if task.status in (TaskStatus.COMPLETED, TaskStatus.FAILED, TaskStatus.CANCELLED):
            return False
        task.cancelled = True
        task.status = TaskStatus.CANCELLED
        task.message = "已取消"
        task.updated_at = datetime.now(timezone.utc).isoformat()
        if task._cancel_event is not None:
            task._cancel_event.set()
        # Cancel blocking child processes (N_m3u8DL-RE / ffprobe / ffmpeg)
        # that asyncio.CancelledError cannot interrupt.
        try:
            from amdl.core_downloader import terminate_active_processes
            terminate_active_processes()
        except Exception:
            pass
        if task._future and not task._future.done():
            task._future.cancel()
        await self._broadcast_status(task)
        return True

    async def delete_task(self, task_id: str) -> bool:
        """Cancel and remove a task completely from history."""
        task = self.get_task(task_id)
        if not task:
            return False
        if task.status in (TaskStatus.PENDING, TaskStatus.RUNNING):
            await self.cancel_task(task_id)
        with self._lock:
            self._tasks.pop(task_id, None)
        for ws in list(task.websockets):
            try:
                await ws.close()
            except Exception:
                pass
        task.websockets.clear()
        return True

    async def clear_finished(self) -> int:
        """Remove all completed, failed, or cancelled tasks."""
        finished_ids = []
        with self._lock:
            for tid, task in self._tasks.items():
                if task.status in (TaskStatus.COMPLETED, TaskStatus.FAILED, TaskStatus.CANCELLED):
                    finished_ids.append(tid)
            for tid in finished_ids:
                self._tasks.pop(tid, None)
        return len(finished_ids)

    # ── Background worker loop ───────────────────────────

    async def _worker_loop(self):
        assert self._queue is not None and self._semaphore is not None
        while True:
            task_id = await self._queue.get()
            task = self.get_task(task_id)
            if not task or task.cancelled:
                self._queue.task_done()
                continue

            async with self._semaphore:
                if task.cancelled:
                    self._queue.task_done()
                    continue

                task.status = TaskStatus.RUNNING
                task.updated_at = datetime.now(timezone.utc).isoformat()
                await self._broadcast_status(task)

                task._future = asyncio.ensure_future(self._execute_download(task_id))
                try:
                    await task._future
                except asyncio.CancelledError:
                    task.status = TaskStatus.CANCELLED
                    task.message = "已取消"
                    task.updated_at = datetime.now(timezone.utc).isoformat()
                    await self._broadcast_status(task)
                except Exception as e:
                    task.status = TaskStatus.FAILED
                    task.message = str(e)
                    task.updated_at = datetime.now(timezone.utc).isoformat()
                    await self._broadcast_status(task)
                finally:
                    self._queue.task_done()

    async def _execute_download(self, task_id: str) -> None:
        """Execute download directly in uvicorn's event loop — no threads."""
        task = self.get_task(task_id)
        if not task or task.cancelled:
            return

        if not callable(_run_download):
            msg = str(_run_download)
            task.status = TaskStatus.FAILED
            task.message = msg
            task.logs.append(f"[FATAL] {msg}")
            task.updated_at = datetime.now(timezone.utc).isoformat()
            await self._broadcast_status(task)
            return

        cancel_event = threading.Event()
        task._cancel_event = cancel_event

        async def on_progress(completed: int, total: int):
            if task.cancelled or cancel_event.is_set():
                raise asyncio.CancelledError("Task cancelled")
            task.progress = (completed, total)
            await self._broadcast_progress(task_id, completed, total)

        def on_item_progress(info: dict):
            if task.cancelled or cancel_event.is_set():
                return
            # Called from yt-dlp's thread; schedule broadcast on the event loop.
            try:
                loop = asyncio.get_running_loop()
                loop.call_soon_threadsafe(
                    lambda: asyncio.create_task(
                        self._send_to_subscribers(task, {
                            "type": "item_progress",
                            "task_id": task_id,
                            **info,
                        })
                    )
                )
            except RuntimeError:
                pass

        async def on_parse_progress(parsing: PlaylistParseProgress | None) -> None:
            if task.cancelled:
                raise asyncio.CancelledError("Task cancelled")
            if parsing is None and task.parsing is None:
                return
            task.parsing = parsing
            await self._send_to_subscribers(task, {
                "type": "parsing",
                "task_id": task_id,
                "parsing": parsing,
            })

        def on_log(msg: str):
            task.append_log(msg)
            logging.getLogger("amdl.task").info(f"[{task_id[:8]}] {msg}")

        from amdl.dependency_manager import DATA_DIR as _data_dir

        options = task.options
        if options is None:
            from amdl.options import DownloadOptions
            options = DownloadOptions.model_construct(**task.kwargs)
        resolved: dict[str, str] = {}
        for key in ("cookies_path", "output_path", "temp_path", "wvd_path"):
            val = getattr(options, key, None)
            if isinstance(val, (str, Path)) and val:
                resolved[key] = str(_resolve_task_path(key, val, _data_dir))
        if resolved:
            options = options.model_copy(update=resolved)
            task.options = options
            task.kwargs.update(resolved)

        try:
            err_count = await _run_download(
                options,
                log_callback=on_log,
                progress_callback=on_progress,
                parse_progress_callback=on_parse_progress,
                item_progress_callback=on_item_progress,
                cancel_event=cancel_event,
            )
        except asyncio.CancelledError:
            raise

        if not task.cancelled:
            task.error_count = err_count
            completed, total = task.progress
            if err_count == 0:
                task.status = TaskStatus.COMPLETED
                task.message = "全部完成"
            elif completed > 0:
                task.status = TaskStatus.COMPLETED
                task.message = f"部分完成（{err_count} 个错误）"
            else:
                task.status = TaskStatus.FAILED
                task.message = f"全部失败（{err_count} 个错误）"
            task.updated_at = datetime.now(timezone.utc).isoformat()
            await self._broadcast_status(task)

    # ── WebSocket broadcasting ──────────────────────────

    async def _broadcast_progress(self, task_id: str, completed: int, total: int):
        task = self.get_task(task_id)
        if not task:
            return
        message = {
            "type": "progress",
            "task_id": task_id,
            "completed": completed,
            "total": total,
            "percent": round(completed / total * 100, 1) if total > 0 else 0,
        }
        await self._send_to_subscribers(task, message)

    async def _broadcast_status(self, task: DownloadTask):
        if task.status != TaskStatus.RUNNING:
            task.parsing = None
        completed, total = task.progress[0], task.progress[1]
        message = {
            "type": "status",
            "task_id": task.id,
            "status": task.status.value,
            "progress": {
                "completed": completed,
                "total": total,
                "percent": round(completed / total * 100, 1) if total > 0 else 0,
            },
            "error_count": task.error_count,
            "message": task.message,
            "parsing": task.parsing,
            "logs": task.get_logs(),
            "updated_at": task.updated_at,
        }
        await self._send_to_subscribers(task, message)

    async def _send_to_subscribers(self, task: DownloadTask, message: dict):
        """Send a message to all WebSocket clients subscribed to this task. Clean up dead connections."""
        dead: list[WebSocket] = []
        for ws in task.websockets:
            try:
                await ws.send_json(message)
            except Exception:
                dead.append(ws)
        for ws in dead:
            try:
                task.websockets.remove(ws)
            except ValueError:
                pass

    # ── WebSocket subscription management ───────────────

    async def subscribe(self, task_id: str, ws: WebSocket) -> bool:
        """Subscribe a WebSocket client to a task's progress updates. Returns False if the task doesn't exist."""
        task = self.get_task(task_id)
        if not task:
            return False
        task.websockets.append(ws)
        # Send current state immediately
        try:
            completed, total = task.progress
            await ws.send_json({
                "type": "subscribed",
                "task_id": task_id,
                "status": task.status.value,
                "progress": {
                    "completed": completed,
                    "total": total,
                    "percent": round(completed / total * 100, 1) if total > 0 else 0,
                },
                "parsing": task.parsing,
                "error_count": task.error_count,
                "message": task.message,
            })
        except Exception:
            pass
        return True

    async def unsubscribe(self, task_id: str, ws: WebSocket):
        task = self.get_task(task_id)
        if task and ws in task.websockets:
            try:
                task.websockets.remove(ws)
            except ValueError:
                pass