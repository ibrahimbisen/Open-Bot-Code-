---
name: ui-ux-pro-max
description: "UI/UX design intelligence for web and mobile. Includes 50+ styles, 161 color palettes, 57 font pairings, 161 product types, 99 UX guidelines, and 25 chart types across 10 stacks (React, Next.js, Vue, Svelte, SwiftUI, React Native, Flutter, Tailwind, and HTML/CSS). Actions: plan, build, create, design, implement, review, fix, improve, optimize, enhance, refactor, and check UI/UX code. Projects: website, landing page, dashboard, admin panel, e-commerce, SaaS, portfolio, blog, and mobile app. Elements: button, modal, navbar, sidebar, card, table, form, and chart. Styles: glassmorphism, claymorphism, minimalism, brutalism, neumorphism, bento grid, dark mode, responsive, skeuomorphism, and flat design. Topics: color systems, accessibility, animation, layout, typography, font pairing, spacing, interaction states, shadow, and gradient."
---

# UI/UX Pro Max - Design Intelligence

Comprehensive design guide for web and mobile applications. Use this skill when the task involves UI structure, visual design decisions, interaction patterns, or user experience quality control.

## When to Apply

**Must Use:**
- Designing new pages (Landing Page, Dashboard, Admin, SaaS, Mobile App)
- Creating or refactoring UI components (buttons, modals, forms, tables, charts)
- Choosing color schemes, typography systems, spacing standards, or layout systems
- Reviewing UI code for user experience, accessibility, or visual consistency
- Implementing navigation structures, animations, or responsive behavior

**Skip:**
- Pure backend logic development
- API or database design only
- Infrastructure or DevOps work

## Rule Categories by Priority

| Priority | Category | Impact | Key Checks |
|----------|----------|--------|------------|
| 1 | Accessibility | CRITICAL | Contrast 4.5:1, Alt text, Keyboard nav, Aria-labels |
| 2 | Touch & Interaction | CRITICAL | Min size 44×44px, 8px+ spacing, Loading feedback |
| 3 | Performance | HIGH | WebP/AVIF, Lazy loading, Reserve space (CLS < 0.1) |
| 4 | Style Selection | HIGH | Match product type, Consistency, SVG icons (no emoji) |
| 5 | Layout & Responsive | HIGH | Mobile-first breakpoints, Viewport meta, No horizontal scroll |
| 6 | Typography & Color | MEDIUM | Base 16px, Line-height 1.5, Semantic color tokens |
| 7 | Animation | MEDIUM | Duration 150–300ms, Motion conveys meaning |
| 8 | Forms & Feedback | MEDIUM | Visible labels, Error near field, Progressive disclosure |
| 9 | Navigation Patterns | HIGH | Predictable back, Bottom nav ≤5, Deep linking |
| 10 | Charts & Data | LOW | Legends, Tooltips, Accessible colors |

## Critical Rules

### Accessibility
- Contrast ratio minimum 4.5:1 for normal text
- Visible focus rings on all interactive elements
- Descriptive alt text for meaningful images
- ARIA labels for icon-only buttons
- Full keyboard navigation support

### Touch & Interaction
- Minimum 44×44pt touch targets
- 8px+ gap between touch targets
- Never rely on hover alone — use tap/click
- Disable buttons during async operations, show spinner
- Visual feedback within 100ms of tap

### Layout & Responsive
- Mobile-first always — design 375px first, then scale up
- Systematic breakpoints: 375 / 768 / 1024 / 1440
- No horizontal scroll on mobile
- Use min-h-dvh not 100vh on mobile
- Consistent max-width on desktop (max-w-6xl / 7xl)

### Typography & Color
- Minimum 16px body text on mobile
- Line-height 1.5–1.75 for body text
- Semantic color tokens — never hardcode hex in components
- Dark mode: use desaturated/lighter tonal variants, not inverted

### Animation
- Duration 150–300ms for micro-interactions
- Use transform/opacity only — never animate width/height/top/left
- Respect prefers-reduced-motion
- Every animation must convey meaning, not just decoration

## Pre-Delivery Checklist

- [ ] No emojis used as icons (use SVG instead)
- [ ] All tappable elements provide clear pressed feedback
- [ ] Touch targets ≥44×44pt
- [ ] Primary text contrast ≥4.5:1 in both light and dark mode
- [ ] Safe areas respected for headers, tab bars, bottom CTA bars
- [ ] Tested on 375px small phone and landscape orientation
- [ ] Reduced-motion and Dynamic Type supported

## Common Professional Mistakes to Avoid
- Using emojis instead of vector icons
- Layout shifts during interaction states
- Inconsistent icon sizing and stroke widths
- Touch targets below 44×44pt minimum
- Missing safe-area insets on notched devices
- Hardcoded colors instead of semantic tokens
- Animations exceeding 300ms or ignoring reduced-motion
