chrome.tabs.query({ active: true, currentWindow: true }).then(tabs => {
  document.title = `Pilot probe: ${tabs.map(tab => tab.title).join(", ")}`;
});
