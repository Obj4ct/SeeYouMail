import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';

interface TooltipState {
  text: string;
  anchorRect: DOMRect;
  preferRight: boolean;
}

const SHOW_DELAY_MS = 180;
const EDGE_PADDING = 8;
const GAP = 8;

function findTooltipTarget(node: EventTarget | null): HTMLElement | null {
  let el = node instanceof HTMLElement ? node : (node as Node | null)?.parentElement ?? null;
  while (el) {
    if (el.hasAttribute('title')) {
      const text = el.getAttribute('title')?.trim();
      if (text) {
        // Move native title to data-tooltip so the browser never draws the ugly default tooltip
        el.setAttribute('data-tooltip', text);
        el.removeAttribute('title');
      } else {
        el.removeAttribute('title');
      }
    }
    if (el.hasAttribute('data-tooltip')) {
      const text = el.getAttribute('data-tooltip')?.trim();
      if (text) return el;
    }
    el = el.parentElement;
  }
  return null;
}

export const TooltipProvider: React.FC = () => {
  const [tip, setTip] = useState<TooltipState | null>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const timerRef = useRef<number | null>(null);
  const activeElRef = useRef<HTMLElement | null>(null);
  const tipRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const clearTimer = () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };

    const hide = () => {
      clearTimer();
      activeElRef.current = null;
      setTip(null);
      setPos(null);
    };

    const handleMouseOver = (e: MouseEvent) => {
      const target = findTooltipTarget(e.target);
      if (!target) {
        hide();
        return;
      }
      if (activeElRef.current === target) return;

      clearTimer();
      activeElRef.current = target;
      const text = target.getAttribute('data-tooltip')?.trim() || '';
      if (!text) {
        hide();
        return;
      }
      const preferRight = Boolean(target.closest('aside'));

      timerRef.current = window.setTimeout(() => {
        if (activeElRef.current !== target || !target.isConnected) return;
        const rect = target.getBoundingClientRect();
        // Skip redundant tooltips when the button already visibly displays the same label
        const visibleText = (target.innerText || '').replace(/\s+/g, ' ').trim();
        const normalizedTip = text.replace(/\s+/g, ' ').trim();
        if (visibleText && rect.width > 64) {
          const isExactOrPrefix =
            normalizedTip === visibleText ||
            visibleText.startsWith(normalizedTip) ||
            (preferRight && visibleText.length > 0 && normalizedTip.startsWith(visibleText));
          if (isExactOrPrefix) return;
        }
        setPos(null);
        setTip({
          text,
          anchorRect: rect,
          preferRight,
        });
      }, SHOW_DELAY_MS);
    };

    const handleMouseOut = (e: MouseEvent) => {
      const current = activeElRef.current;
      if (!current) return;
      const related = e.relatedTarget as Node | null;
      if (related && current.contains(related)) return;
      hide();
    };

    document.addEventListener('mouseover', handleMouseOver, true);
    document.addEventListener('mouseout', handleMouseOut, true);
    document.addEventListener('mousedown', hide, true);
    document.addEventListener('scroll', hide, true);
    window.addEventListener('blur', hide);
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') hide();
    };
    document.addEventListener('keydown', handleKeyDown, true);

    return () => {
      clearTimer();
      document.removeEventListener('mouseover', handleMouseOver, true);
      document.removeEventListener('mouseout', handleMouseOut, true);
      document.removeEventListener('mousedown', hide, true);
      document.removeEventListener('scroll', hide, true);
      window.removeEventListener('blur', hide);
      document.removeEventListener('keydown', handleKeyDown, true);
    };
  }, []);

  useLayoutEffect(() => {
    if (!tip || !tipRef.current) return;
    const tipRect = tipRef.current.getBoundingClientRect();
    const { anchorRect, preferRight } = tip;
    const vw = window.innerWidth;
    const vh = window.innerHeight;

    let left = 0;
    let top = 0;

    if (preferRight && anchorRect.right + GAP + tipRect.width + EDGE_PADDING <= vw) {
      left = anchorRect.right + GAP;
      top = anchorRect.top + (anchorRect.height - tipRect.height) / 2;
    } else {
      left = anchorRect.left + (anchorRect.width - tipRect.width) / 2;
      // Prefer above; flip below when near the top edge
      if (anchorRect.top - GAP - tipRect.height >= EDGE_PADDING) {
        top = anchorRect.top - GAP - tipRect.height;
      } else {
        top = anchorRect.bottom + GAP;
      }
    }

    // Clamp inside viewport  
    left = Math.max(EDGE_PADDING, Math.min(left, vw - tipRect.width - EDGE_PADDING));
    top = Math.max(EDGE_PADDING, Math.min(top, vh - tipRect.height - EDGE_PADDING));

    setPos({ left, top });
  }, [tip]);

  if (!tip) return null;

  return (
    <div
      ref={tipRef}
      role="tooltip"
      style={{
        left: pos ? `${pos.left}px` : '-9999px',
        top: pos ? `${pos.top}px` : '-9999px',
        visibility: pos ? 'visible' : 'hidden',
      }}
      className="glass-tooltip tooltip-enter pointer-events-none fixed z-[90] max-w-[260px] break-words rounded-lg px-2.5 py-1.5 text-[11px] font-medium leading-snug"
    >
      {tip.text}
    </div>
  );
};
