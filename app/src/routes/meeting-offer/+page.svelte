<script lang="ts">
  // The meeting offer as a floating banner (macOS). This page is the only content of a small
  // transparent panel that shows above every app. The main window decides when an offer exists
  // and sends the words already translated (set_meeting_offer). This page draws the offer, tells
  // the backend how much room it needs, and reports the answer.
  import "@fontsource-variable/geist";
  import "$lib/theme.css";
  import { invoke } from "@tauri-apps/api/core";
  import { onMount, tick } from "svelte";
  import { fly } from "svelte/transition";

  type Offer = {
    kind: "detected" | "ended";
    text: string;
    accept: string;
    dismiss: string;
    theme: string;
    lang: string;
  };

  // Room around the banner inside the panel, in px, for its shadow. The panel's top edge sits
  // directly below the menu bar, so `top` is also the gap between the menu bar and the banner.
  const ROOM = { top: 12, side: 24, bottom: 30 };

  let offer = $state<Offer | null>(null);
  let banner = $state<HTMLDivElement>();

  async function show(next: Offer | null) {
    offer = next;
    if (!next) return;
    document.documentElement.dataset.theme = next.theme;
    document.documentElement.lang = next.lang;
    await tick();
    fit();
  }

  // The panel takes the banner's size plus the room above, so it covers no more of the screen than
  // it must. The panel comes on screen with this call.
  function fit() {
    if (!banner) return;
    const box = banner.getBoundingClientRect();
    invoke("meeting_offer_fit", {
      width: Math.ceil(box.width) + 2 * ROOM.side,
      height: Math.ceil(box.height) + ROOM.top + ROOM.bottom,
    }).catch(() => {});
  }

  function answer(accept: boolean) {
    offer = null;
    invoke("meeting_offer_answer", { accept }).catch(() => {});
  }

  // A size change after the first measurement (the font arriving) fits the panel again.
  $effect(() => {
    if (!banner) return;
    const observer = new ResizeObserver(fit);
    observer.observe(banner);
    return () => observer.disconnect();
  });

  onMount(() => {
    // The backend calls this whenever the offer changes, the way it drives the dictation pill.
    let pushed = false;
    (window as unknown as { wispOffer: typeof show }).wispOffer = (next) => {
      pushed = true;
      return show(next);
    };
    // An offer that was set before this page was ready. If the backend has sent a change since
    // this question was asked, that change is newer than the answer, so the answer is dropped.
    invoke<Offer | null>("meeting_offer_current")
      .then((current) => {
        if (!pushed) show(current);
      })
      .catch(() => {});
    // Load the banner's font now, so the first offer is measured with it.
    void document.fonts.load('600 13px "Geist Variable"');
  });
</script>

{#if offer}
  <div
    class="notice meeting-offer"
    role="status"
    style:top="{ROOM.top}px"
    style:left="{ROOM.side}px"
    bind:this={banner}
    transition:fly={{ y: -8, duration: 150 }}
  >
    <span class="notice-text"><strong>{offer.text}</strong></span>
    <span class="notice-actions">
      <button class="btn outline sm" onclick={() => answer(true)}>{offer.accept}</button>
      <button class="btn ghost sm" onclick={() => answer(false)}>{offer.dismiss}</button>
    </span>
  </div>
{/if}

<style>
  /* Only the banner shows. The page is transparent, and so is the panel around it. */
  :global(html),
  :global(body) {
    margin: 0;
    background: transparent;
    overflow: hidden;
  }

  :global(body) {
    color: var(--text);
    font-family: var(--font-sans);
    -webkit-font-smoothing: antialiased;
    text-rendering: optimizeLegibility;
    cursor: default;
    -webkit-user-select: none;
    user-select: none;
  }

  /* The rules below are the main window's own notice and button rules (routes/+page.svelte), so
     the banner looks here as it did inside that window. The hover rules are left out: the panel
     never takes keyboard focus, and the web view follows the pointer only in a focused window.
     With them, a button kept its hover look on the next offer after a click. */
  .notice {
    display: flex;
    align-items: center;
    gap: 12px;
    background: var(--surface-active);
    border: 1px solid color-mix(in srgb, var(--accent) 30%, var(--border));
    border-radius: 10px;
    padding: 9px 12px;
    font-size: 13px;
    line-height: 1.45;
  }

  /* Sized by its content up to the same limit as before, whatever the panel's width is. */
  .meeting-offer {
    position: absolute;
    width: max-content;
    max-width: 620px;
    background: var(--bg);
    box-shadow: 0 6px 24px rgb(0 0 0 / 0.14);
  }

  .notice-text {
    flex: 1;
    min-width: 0;
    color: var(--muted);
  }

  .notice-text strong {
    color: var(--text);
    font-weight: 600;
  }

  .notice-actions {
    flex: none;
    display: flex;
    gap: 7px;
  }

  .btn {
    font-family: inherit;
    font-size: 14px;
    font-weight: 500;
    border-radius: 9px;
    padding: 8px 18px;
    border: 1px solid transparent;
    cursor: pointer;
    background: var(--surface);
    color: var(--text);
    white-space: nowrap;
  }

  .btn.sm {
    font-size: 12.5px;
    padding: 6px 11px;
    border-radius: 8px;
  }

  .btn.outline {
    background: transparent;
    border-color: var(--accent);
    color: var(--accent);
  }

  .btn.ghost {
    background: transparent;
    border-color: var(--border-strong);
    color: var(--muted);
  }
</style>
