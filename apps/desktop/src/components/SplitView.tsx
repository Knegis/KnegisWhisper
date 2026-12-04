import { createContext, useContext, useEffect, useLayoutEffect, useRef, type ReactNode } from "react";

import { Icon } from "./Icon";

/**
 * Whether the list panel is collapsed, and how to change it.
 *
 * A context rather than props because the state belongs to the window while the
 * page that draws a panel renders its own `SplitView`: `App.tsx` holds it, so it
 * can collapse the panel when the window narrows past 900px, and threading it
 * through a view's props to reach one attribute is what this saves.
 */
export const PanelCollapsed = createContext<{ collapsed: boolean; toggle: () => void }>({ collapsed: false, toggle: () => {} });

/**
 * The button that shows and hides the list panel. There is one at a time, so the
 * press removes the button pressed and focus moves to the one that replaces it
 * rather than dropping to the page:
 *
 * - `place="panel"`: inside the panel while it is open, among the page's own
 *   actions. Drawn only then; the hidden panel stays mounted and would otherwise
 *   keep a second one.
 * - With the panel closed, on the page, so it never goes away along with what it
 *   would bring back. An open note draws it on its date line (`NoteWorkspace`),
 *   where it scrolls away with the note (the owner's ask, 2026-11-22). Where the
 *   page has no such line -- Trash, no note open -- `SplitView` draws it over
 *   the page's corner, which is where every page had it before.
 */
export function ListToggle({ place = "page" }: { place?: "panel" | "page" }) {
  const { collapsed, toggle } = useContext(PanelCollapsed);
  const label = collapsed ? "Show list" : "Hide list";
  if (place === "panel" && collapsed) return null;
  return (
    <button
      type="button"
      className="list-toggle"
      data-collapsed={collapsed}
      aria-label={label}
      title={label}
      aria-expanded={!collapsed}
      aria-controls="list-panel"
      onClick={() => {
        toggle();
        requestAnimationFrame(() => document.querySelector<HTMLElement>(".list-toggle")?.focus());
      }}
    >
      <Icon name="panel" size={16} />
    </button>
  );
}

/**
 * A list panel beside a main area, inside the card.
 *
 * `hidden` rather than unmounting, so a collapsed panel keeps its scroll
 * position and whatever its page put in it. `styles.css` restates
 * `[hidden]` for `.list-panel`, because the panel's own `display: flex`
 * would otherwise outrank the browser's `display: none`.
 *
 * `id="list-panel"` is what the toggle names in `aria-controls`. One page shows
 * at a time, so one `SplitView` is mounted and the id is unique in the document.
 * The panel draws its own toggle (`ListToggle`), wherever suits its actions.
 * `toggleInMain` says the main area draws the closed panel's toggle itself.
 *
 * A collapsed panel is `inert` as well as `hidden`. It slides shut over 0.4s
 * and is only invisible at the end of that (`.list-panel[hidden]` in
 * `styles.css`), so without `inert` its buttons took focus for those 0.4s and
 * then dropped it to the page (KNEG-581). Focus that the collapse would strand
 * goes to the Show list button, in the three ways it can be stranded: it is in
 * the panel as the panel collapses; it is in a menu opened from the panel that
 * the collapsing resize closes; or it left the panel for a dialog and the
 * dialog closes after the collapse, when the browser cannot hand it back.
 */
export function SplitView({ label, panel, toggleInMain = false, children }: { label: string; panel: ReactNode; toggleInMain?: boolean; children: ReactNode }) {
  const { collapsed } = useContext(PanelCollapsed);
  const aside = useRef<HTMLElement>(null);
  // Whether focus was last in the panel. A dialog counts as still there, and so does a menu
  // drawn outside the panel (`role="dialog"`, as Notes' folder menu is): both are left for
  // the place they were opened from. A press counts as well as a focus, because a press on
  // the page's own ground takes focus from the panel and focuses nothing.
  const fromPanel = useRef(false);
  useEffect(() => {
    const track = (event: Event) => {
      const target = event.target as Element;
      if (!target.closest('dialog, [role="dialog"]')) fromPanel.current = aside.current?.contains(target) ?? false;
    };
    document.addEventListener("focusin", track);
    document.addEventListener("pointerdown", track);
    return () => { document.removeEventListener("focusin", track); document.removeEventListener("pointerdown", track); };
  }, []);
  useLayoutEffect(() => {
    if (!collapsed) return;
    const showList = () => document.querySelector<HTMLButtonElement>('button[aria-controls="list-panel"]')?.focus();
    const onPage = (active: Element | null) => !active || active === document.body;
    // In the panel as it collapses; or already on the page, because what held focus was a menu
    // opened from the panel that the same resize closed (Notes closes its menus on resize).
    const active = document.activeElement;
    if (aside.current?.contains(active) || (fromPanel.current && onPage(active))) showList();
    // `close` does not bubble, so it is caught on the way down. By now the browser has tried to
    // return focus to whatever opened the dialog; in the inert panel that leaves it on the page
    // or, until the next frame, on a button of the closed dialog.
    const onClose = (event: Event) => {
      const now = document.activeElement;
      const stranded = onPage(now) || (event.target as Element).contains(now) || aside.current?.contains(now);
      if (fromPanel.current && stranded) showList();
    };
    document.addEventListener("close", onClose, true);
    return () => document.removeEventListener("close", onClose, true);
  }, [collapsed]);
  return (
    <div className="split" data-list-collapsed={collapsed}>
      {collapsed && !toggleInMain ? <ListToggle /> : null}
      <aside ref={aside} id="list-panel" className="list-panel" aria-label={label} hidden={collapsed} inert={collapsed}>
        {panel}
      </aside>
      <div className="split-main">{children}</div>
    </div>
  );
}
