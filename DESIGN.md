# DESIGN.md — ChalzDock Visual & Taste Rules

Before building or changing UI in ChalzDock, read this file.

## Surfaces & Translucent Glass
- **Match `System Monitor` clear smoked glass by default (`apply_dwm_acrylic(hwnd, cfg.acrylic_backdrop)`, `16px` radius, `cfg.dock_opacity.clamp(0.42, 0.90)` neutral smoked fill `(0.055, 0.058, 0.064)` with `1px` silver specular rim). Only enable Windows DWM Acrylic when `cfg.acrylic_backdrop` is toggled ON.**
  Why: Windows 11 DWM Acrylic adds a heavy ~75% grey haze that hides the desktop wallpaper; Chalz wants clear smoked transparency matching `System Monitor` while keeping text crisp with subtle smoked control wells (`~0.30–0.42` fill) and bright `#F5F7FB` ink.
  <!-- 2026-11-29: "its not look like this bruh so thats not trabsparent" (showing System Monitor) / "KEEP IT LIKE OUR THEME" -->
- **Separate navigation sidebars from content panes with two distinct neutral obsidian/zinc glass layers and a full-height 1px hairline divider.**
  Why: layered neutral surfaces create authentic macOS/Raycast depth without relying on heavy card borders.
- **Keep inset control groups minimal (`#18181B` tint, 12px radius, 1px `rgba(255,255,255,0.08)` hairline) and never nest cards inside cards.**

## Color & Restraint
- **Use Chalz's monochrome obsidian + brushed platinum palette (`#121317` / `#18181B` / `#242429` surfaces, `#E4E4E7` platinum primary accent, `#9EA3B0` muted ink). Never use loud neon cyan sliders or bright green switches.**
  Why: saturated generic cyan/green controls clash with Chalz's flagship obsidian-platinum aesthetic (`ChalzBot` DNA) and read as AI slop.
  <!-- 2026-11-29: "ui looks ugly and ai slop" -->
- **Never draw a one-sided colored vertical bar along the edge of a rounded tab or card.**
  Why: one-sided accent bars are a generic dashboard cliché; indicate active selection with a subtle raised pill fill (`#242429`), specular top highlight, and crisp white icon/text.

## Icons & Brand Identity
- **Every major app icon and Settings section icon uses Chalz's unified mascot-holding-icon emblem (`assets/chalzdock-*.png`): dark graphite squircle, prominent luminous platinum foreground symbol, subtle dark-graphite Chalz mascot hugging it from behind.**
  Why: the symbol and title must read first while keeping cohesive Chalz brand personality across every section.
  <!-- 2026-11-29: "all icon with be our like the logo with gear not just settings but all icon in the settings" -->
- **Keep inline 16px row glyphs as crisp single-weight monochrome vectors (`#A1A5B2` / `#E4E4E7`).**
  Why: detailed mascot illustrations lose legibility below 22px; section icons carry the mascot emblem while row glyphs keep dense controls razor-sharp.

## Controls, Layout & Copy
- **Always use icon-only buttons for universal actions (`Reset`, `Quit`, `Close`, `Add`, `Refresh`, `Blur`) — never render text words inside action pills when a standard icon already conveys the meaning.**
  Why: text labels on universal icon actions add clutter and violate Chalz's icon-first aesthetic.
  <!-- 2026-11-29: "avoid too much text when the icon can explain it" / "ohh why this is text not icon?? did i teall you to use and icon if icon can handle the meaning not text?" -->
- **Avoid explanatory prose when an icon, 1–2 word label, and live tabular value pill already explain the control.**
- **Use slim 4px recessed slider rails with brushed-platinum fill and a tactile 14px circular thumb, plus refined platinum/obsidian pill switches (34x19px).**
- **Include a live miniature visual preview at the top of layout tabs (Dock, Island) that reflects slider changes in real time.**
- **Opening Settings must collapse the expanded Dynamic Island so popups never collide or overlap.**
