/**
 * Subtle Motion.dev enhancements for the field manual (pinned ESM build).
 * Progressive enhancement: content is visible without this module.
 * Respects prefers-reduced-motion and avoids layout shift.
 */
import { animate, inView, stagger } from "/js/motion-12.23.24.mjs";

const reduce = matchMedia("(prefers-reduced-motion: reduce)");
if (reduce.matches) {
  // Ensure anything previously prepared stays fully visible.
  document.querySelectorAll(".rise").forEach((el) => {
    el.style.opacity = "1";
    el.style.transform = "none";
  });
} else {
  document.documentElement.classList.add("js-motion");

  const riseTargets = [
    ...document.querySelectorAll("main .figure, main .transcript, main h2, main table, main .note, main .pager"),
  ];
  for (const el of riseTargets) el.classList.add("rise");

  inView(
    ".rise",
    (element) => {
      element.classList.add("is-in");
      animate(
        element,
        { opacity: 1, y: 0 },
        { duration: 0.45, easing: [0.22, 1, 0.36, 1] },
      );
    },
    { amount: 0.2, margin: "0px 0px -8% 0px" },
  );

  // Terminal clips play only while they are in view, and only when motion is allowed.
  // With reduced motion they keep the poster and the native controls.
  for (const clip of document.querySelectorAll("video[data-inview]")) {
    inView(
      clip,
      () => {
        clip.play().catch(() => {});
        return () => clip.pause();
      },
      { amount: 0.35 },
    );
  }

  const rows = document.querySelectorAll("main table tbody tr");
  if (rows.length) {
    for (const row of rows) {
      row.style.opacity = "0";
      row.style.transform = "translateY(8px)";
    }
    inView(
      "main table",
      () => {
        animate(
          rows,
          { opacity: 1, y: 0 },
          { delay: stagger(0.045), duration: 0.35, easing: [0.22, 1, 0.36, 1] },
        );
      },
      { amount: 0.15 },
    );
  }

  // Line-by-line reveal for the home transcript (content already in DOM).
  const transcript = document.querySelector("[data-reveal-transcript]");
  if (transcript) {
    const lines = [...transcript.querySelectorAll(".line")];
    for (const line of lines) {
      line.style.opacity = "0";
      line.style.transform = "translateY(6px)";
    }
    inView(
      transcript,
      () => {
        animate(
          lines,
          { opacity: 1, y: 0 },
          { delay: stagger(0.035), duration: 0.28, easing: [0.22, 1, 0.36, 1] },
        );
      },
      { amount: 0.25 },
    );
  }
}

// Soft focus/hover already handled in CSS; keep a tiny brand blink only when motion is ok.
reduce.addEventListener?.("change", () => {
  // Reload styling class if the user flips the OS setting mid-session.
  location.reload();
});
