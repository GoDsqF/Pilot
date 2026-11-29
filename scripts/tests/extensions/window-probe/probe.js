// Start the worker on installation so the test can query it over DevTools.
chrome.runtime.onInstalled.addListener(() => {});

chrome.runtime.onMessage.addListener(({ url }, _sender, reply) => {
  chrome.downloads.download({ url, filename: "probe/worker.png" }).then(reply);
  return true;
});
