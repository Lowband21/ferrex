// The poster links to a playable file even without the dialog.
const clip = document.querySelector(".play-scene");
const viewer = document.querySelector("#screening");

if (clip && viewer && typeof viewer.showModal === "function") {
  const video = viewer.querySelector("video");
  const close = viewer.querySelector("button");
  const fallback = viewer.querySelector("a");
  clip.setAttribute("aria-haspopup", "dialog");

  clip.addEventListener("click", (event) => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button) return;
    event.preventDefault();
    const tall = matchMedia("(max-width: 620px) and (orientation: portrait)").matches;
    const mp4 = tall ? clip.dataset.portrait : clip.href;
    const webm = mp4.replace(/\.mp4$/, ".webm");
    fallback.href = mp4;
    video.poster = tall ? video.dataset.tall : video.dataset.wide;
    if (video.dataset.captions) {
      const captions = document.createElement("track");
      captions.kind = "captions";
      captions.srclang = "en";
      captions.label = "English";
      captions.src = video.dataset.captions;
      video.append(captions);
    }
    video.playsInline = true;
    video.src = video.canPlayType('video/webm; codecs="vp9"') ? webm : mp4;
    viewer.classList.toggle("portrait", tall);
    viewer.showModal();
    // Native playback controls and the file link remain if playback is blocked.
    video.play().catch(() => {});
  });

  close.addEventListener("click", () => viewer.close());
  viewer.addEventListener("close", () => {
    video.pause();
    video.removeAttribute("src");
    video.removeAttribute("poster");
    video.replaceChildren();
    video.load();
    clip.focus({ preventScroll: true });
  });
}
