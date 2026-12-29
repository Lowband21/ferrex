// Both links still open the MP4 without JavaScript or a native dialog.
const viewer = document.querySelector("#screening");

if (viewer && typeof viewer.showModal === "function") {
  const video = viewer.querySelector("video");
  const close = viewer.querySelector("button");
  let opener;

  function playFilm(event) {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button) return;
    event.preventDefault();
    opener = event.currentTarget;
    const mp4 = opener.href;
    const useWebM = !video.canPlayType('video/mp4; codecs="avc1.640028, mp4a.40.2"') &&
      video.canPlayType('video/webm; codecs="vp9, opus"');
    video.poster = video.dataset.poster;
    const captions = document.createElement("track");
    captions.kind = "captions";
    captions.srclang = "en";
    captions.label = "English";
    captions.src = video.dataset.captions;
    video.append(captions);
    video.playsInline = true;
    video.src = useWebM ? mp4.replace(/\.mp4$/, ".webm") : mp4;
    viewer.showModal();
    // Native playback controls and the file link remain if playback is blocked.
    video.play().catch(() => {});
  }

  for (const link of document.querySelectorAll("a[data-film]")) {
    link.setAttribute("aria-haspopup", "dialog");
    link.addEventListener("click", playFilm);
  }
  close.addEventListener("click", () => viewer.close());
  viewer.addEventListener("close", () => {
    video.pause();
    video.removeAttribute("src");
    video.removeAttribute("poster");
    video.replaceChildren();
    video.load();
    opener?.focus({ preventScroll: true });
  });
}
