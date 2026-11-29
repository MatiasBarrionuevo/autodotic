import { useState } from "react";

interface Props {
  label: string;
  question: string;
  confirmLabel: string;
  onConfirm: () => void | Promise<void>;
  className?: string;
}

/**
 * A button that asks for confirmation inline. We can't use window.confirm():
 * Tauri's macOS webview doesn't implement it and silently answers "Cancel".
 */
export default function ConfirmButton({ label, question, confirmLabel, onConfirm, className }: Props) {
  const [asking, setAsking] = useState(false);
  if (!asking) {
    return (
      <button className={className} onClick={() => setAsking(true)}>
        {label}
      </button>
    );
  }
  return (
    <span className="confirm-inline" role="group" aria-label={question}>
      <span>{question}</span>{" "}
      <button
        className={className}
        onClick={() => {
          setAsking(false);
          void onConfirm();
        }}
      >
        {confirmLabel}
      </button>{" "}
      <button onClick={() => setAsking(false)}>Keep</button>
    </span>
  );
}
