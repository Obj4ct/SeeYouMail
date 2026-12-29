import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';

export interface ContextMenuItem {
  label: string;
  icon?: React.ReactNode;
  danger?: boolean;
  disabled?: boolean;
  dividerBefore?: boolean;
  onClick: () => void;
}

export interface ContextMenuState {
  x: number;
  y: number;
  items: ContextMenuItem[];
}

interface Props {
  menu: ContextMenuState | null;
  onClose: () => void;
}

export const ContextMenu: React.FC<Props> = ({ menu, onClose }) => {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useEffect(() => {
    if (!menu) {
      setPos(null);
      return;
    }
    const handleClose = () => onClose();
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('resize', handleClose);
    window.addEventListener('scroll', handleClose, true);
    window.addEventListener('blur', handleClose);
    window.addEventListener('keydown', handleKeyDown, true);
    return () => {
      window.removeEventListener('resize', handleClose);
      window.removeEventListener('scroll', handleClose, true);
      window.removeEventListener('blur', handleClose);
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [menu, onClose]);

  useLayoutEffect(() => {
    if (!menu || !ref.current) return;
    const rect = ref.current.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const pad = 8;
    const left = Math.max(pad, Math.min(menu.x, vw - rect.width - pad));
    const top = Math.max(pad, Math.min(menu.y, vh - rect.height - pad));
    setPos({ left, top });
  }, [menu]);

  if (!menu || menu.items.length === 0) return null;

  return (
    <div
      className="fixed inset-0 z-[100]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <div
        ref={ref}
        style={{
          left: pos ? `${pos.left}px` : `${menu.x}px`,
          top: pos ? `${pos.top}px` : `${menu.y}px`,
          visibility: pos ? 'visible' : 'hidden',
        }}
        className="glass-pill tooltip-enter fixed w-max min-w-[180px] max-w-[260px] overflow-hidden rounded-xl border border-slate-200/80 p-1.5 shadow-2xl dark:border-white/15"
      >
        {menu.items.map((item, idx) => (
          <React.Fragment key={`${item.label}-${idx}`}>
            {item.dividerBefore && (
              <div className="my-1 border-t border-slate-200/70 dark:border-white/10" />
            )}
            <button
              type="button"
              disabled={item.disabled}
              onClick={() => {
                onClose();
                if (!item.disabled) item.onClick();
              }}
              className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs font-medium transition disabled:opacity-40 ${
                item.danger
                  ? 'text-rose-600 hover:bg-rose-50 dark:text-rose-400 dark:hover:bg-rose-950/50'
                  : 'text-slate-700 hover:bg-slate-100 dark:text-slate-200 dark:hover:bg-white/10'
              }`}
            >
              {item.icon && <span className="flex h-4 w-4 shrink-0 items-center justify-center opacity-80">{item.icon}</span>}
              <span className="truncate">{item.label}</span>
            </button>
          </React.Fragment>
        ))}
      </div>
    </div>
  );
};
