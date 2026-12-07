chrome.tabs.query({ active: true, currentWindow: true }).then(tabs => {
  document.title = `Pilot probe: ${tabs.map(tab => tab.title).join(", ")}`;
  const button = document.querySelector("#download");
  const url = new URL("image-test.png", tabs[0].url).href;
  button.disabled = false;
  button.addEventListener("click", async () => {
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob(["Pilot popup download"], { type: "text/plain" }));
    link.download = "popup-blob.txt";
    link.click();

    await chrome.downloads.download({ url, filename: "probe/popup.png" });
    await chrome.runtime.sendMessage({ url });
  });
});

document.querySelector("#settings").addEventListener("click", async event => {
  event.preventDefault();
  const [tab] = await chrome.tabs.query({ active: true });
  await chrome.tabs.create({ url: chrome.runtime.getURL("options.html"), index: tab.index + 1 });
});
