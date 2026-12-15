import React, { useRef, useState } from "react";
import { FileArchive, FolderUp, Loader2, Upload } from "lucide-react";
import { packDataTransfer, packFileList, PackedDrop } from "../lib/tarPacker";
import { Button } from "./InkPrimitives";

export function DropDeployZone({
  onPacked,
  onError,
  busy = false,
  compact = false,
  label = "Drop project folder or archive (.zip, .tar.gz)",
}: {
  onPacked: (packed: PackedDrop) => void;
  onError?: (msg: string) => void;
  busy?: boolean;
  compact?: boolean;
  label?: string;
}) {
  const folderInputRef = useRef<HTMLInputElement>(null);
  const archiveInputRef = useRef<HTMLInputElement>(null);
  const [dragOver, setDragOver] = useState(false);
  const [packing, setPacking] = useState(false);
  const [lastPacked, setLastPacked] = useState<PackedDrop | null>(null);

  const handlePackedResult = (packed: PackedDrop) => {
    setLastPacked(packed);
    onPacked(packed);
  };

  const handleDrop = async (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    setDragOver(false);
    if (busy || packing) return;
    setPacking(true);
    try {
      const packed = await packDataTransfer(e.dataTransfer);
      handlePackedResult(packed);
    } catch (err: unknown) {
      onError?.(err instanceof Error ? err.message : "Failed to package dropped files");
    } finally {
      setPacking(false);
    }
  };

  const handleFilesSelected = async (files: FileList | null) => {
    if (!files || files.length === 0 || busy || packing) return;
    setPacking(true);
    try {
      const packed = await packFileList(files);
      handlePackedResult(packed);
    } catch (err: unknown) {
      onError?.(err instanceof Error ? err.message : "Failed to package selected files");
    } finally {
      setPacking(false);
    }
  };

  const isBusy = busy || packing;

  return (
    <div
      onDragOver={(e) => {
        e.preventDefault();
        if (!isBusy) setDragOver(true);
      }}
      onDragLeave={(e) => {
        e.preventDefault();
        setDragOver(false);
      }}
      onDrop={handleDrop}
      className={`dd-dropzone ${dragOver ? "dd-dropzone-active" : ""} ${
        compact ? "p-4" : "p-6 sm:p-8"
      } text-left`}
    >
      <input
        ref={folderInputRef}
        type="file"
        multiple
        webkitdirectory=""
        className="hidden"
        onChange={(e) => {
          handleFilesSelected(e.target.files);
          e.target.value = "";
        }}
      />
      <input
        ref={archiveInputRef}
        type="file"
        accept=".zip,.tar.gz,.tgz,.tar"
        className="hidden"
        onChange={(e) => {
          handleFilesSelected(e.target.files);
          e.target.value = "";
        }}
      />

      <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
        <div className="flex items-start gap-3.5 min-w-0">
          <div
            className={`h-10 w-10 rounded-lg border flex items-center justify-center shrink-0 transition-colors ${
              dragOver
                ? "bg-[var(--dd-accent)]/15 border-[var(--dd-accent)] text-[var(--dd-accent)]"
                : "bg-[var(--dd-surface)] border-[var(--dd-border-strong)] text-[var(--dd-accent)]"
            }`}
          >
            {isBusy ? (
              <Loader2 className="h-5 w-5 animate-spin shrink-0" />
            ) : (
              <Upload className="h-5 w-5 shrink-0" />
            )}
          </div>
          <div className="min-w-0 space-y-1">
            <div className="text-sm font-semibold text-[var(--dd-ink)]">
              {packing ? "Compressing source bundle..." : busy ? "Inspecting & uploading bundle..." : label}
            </div>
            <p className="text-xs text-[var(--dd-muted)] leading-relaxed">
              Automatically strips <code>node_modules</code>, <code>.git</code>, and{" "}
              <code>target</code>, then builds on-host with BuildKit cache.
            </p>
            {lastPacked && (
              <div className="pt-1 space-y-1">
                <div className="text-xs font-medium text-[var(--dd-teal)] tabular-nums">
                  Ready: <span className="font-mono">{lastPacked.filename}</span> —{" "}
                  {lastPacked.isArchivePassthrough
                    ? "archive passthrough"
                    : `${lastPacked.fileCount} files (${lastPacked.skippedCount} ignored)`}{" "}
                  ({(lastPacked.blob.size / 1024).toFixed(1)} KB compressed)
                </div>
                {lastPacked.subAppHints && lastPacked.subAppHints.length > 0 && (
                  <div className="text-[11px] text-[var(--dd-amber)]">
                    Nested folders detected:{" "}
                    {lastPacked.subAppHints.map((h) => `${h.path}/ (${h.label})`).join(", ")}
                  </div>
                )}
              </div>
            )}
          </div>
        </div>

        <div className="grid grid-cols-2 sm:flex items-center gap-2 shrink-0">
          <Button
            size="sm"
            variant="secondary"
            disabled={isBusy}
            onClick={() => folderInputRef.current?.click()}
          >
            <FolderUp className="h-3.5 w-3.5 shrink-0 text-[var(--dd-accent)]" />
            <span>Select Folder</span>
          </Button>
          <Button
            size="sm"
            variant="secondary"
            disabled={isBusy}
            onClick={() => archiveInputRef.current?.click()}
          >
            <FileArchive className="h-3.5 w-3.5 shrink-0 text-[var(--dd-teal)]" />
            <span>Select Archive</span>
          </Button>
        </div>
      </div>
    </div>
  );
}
