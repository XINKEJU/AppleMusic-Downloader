"use client";

import { useState, useRef, type KeyboardEvent } from "react";

interface TagInputProps {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
}

export function parseTags(value: string): string[] {
  return value
    .split("\n")
    .map((s) => s.trim())
    .filter(Boolean);
}

export default function TagInput({ value, onChange, placeholder }: TagInputProps) {
  const tags = parseTags(value);
  const [input, setInput] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);

  const add = (tag: string) => {
    const trimmed = tag.trim();
    if (!trimmed) return;
    if (tags.includes(trimmed)) {
      setInput("");
      return;
    }
    onChange([...tags, trimmed].join("\n"));
    setInput("");
  };

  const remove = (index: number) => {
    const next = tags.filter((_, i) => i !== index);
    onChange(next.join("\n"));
  };

  const handleKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      add(input);
    } else if (e.key === "Backspace" && input === "" && tags.length > 0) {
      remove(tags.length - 1);
    }
  };

  const handleContainerClick = () => {
    inputRef.current?.focus();
  };

  // 失去焦点时提交当前输入（点击 Submit 按钮时也会触发）
  const handleBlur = () => {
    add(input);
  };

  return (
    <div className="tag-input" onClick={handleContainerClick}>
      {tags.map((tag, i) => (
        <span key={`${tag}-${i}`} className="tag-chip">
          <span className="max-w-[260px] truncate">{tag}</span>
          <button
            type="button"
            aria-label="remove"
            onClick={(e) => {
              e.stopPropagation();
              remove(i);
            }}
            className="tag-chip-remove"
          >
            <svg width="8" height="8" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round">
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </span>
      ))}
      <input
        ref={inputRef}
        className="tag-input-field"
        placeholder={tags.length === 0 ? placeholder : ""}
        value={input}
        onChange={(e) => setInput(e.target.value)}
        onKeyDown={handleKeyDown}
        onBlur={handleBlur}
      />
    </div>
  );
}
