// Included by tabs_api.cc in Pilot's Windows CEF build. All entry points run
// on Chromium's UI thread. Strings passed to callbacks live until they return.
#include "base/no_destructor.h"
#include "chrome/browser/extensions/extension_action_runner.h"
#include "chrome/browser/extensions/webstore_install_with_prompt.h"
#include "components/crx_file/id_util.h"
#include "components/sessions/content/session_tab_helper.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/extension_action.h"
#include "extensions/browser/extension_action_manager.h"
#include "extensions/browser/extension_registry.h"

namespace cef {
content::WebContents* GetPilotAlloyContents(int browser_id);
}

namespace extensions::pilot {

struct Tab {
  base::WeakPtr<content::WebContents> contents;
  int index;
  bool active;
  bool pinned;
};

struct Window {
  SessionID id = SessionID::NewUnique();
  bool focused = false;
  bool private_mode = false;
  std::map<int, Tab> tabs;

  bool VisibleTo(ExtensionFunction* function) const {
    return !private_mode && std::ranges::any_of(tabs, [&](const auto& entry) {
      auto* contents = entry.second.contents.get();
      return contents && contents->GetBrowserContext() == function->browser_context();
    });
  }
};

auto& Windows() {
  static base::NoDestructor<std::map<uint64_t, Window>> windows;
  return *windows;
}

content::WebContents* NormalContents(int browser_id) {
  auto* contents = cef::GetPilotAlloyContents(browser_id);
  if (!contents || contents->GetBrowserContext()->IsOffTheRecord()) {
    return nullptr;
  }
  return contents;
}

extern "C" __declspec(dllexport) void pilot_extension_window_v1(
    uint64_t window, int focused, int private_mode) {
  if (private_mode < 0) {
    Windows().erase(window);
    return;
  }
  Window& state = Windows()[window];
  state.focused = focused;
  state.private_mode = private_mode;
  // Window and tab calls form a synchronous snapshot on the UI thread.
  state.tabs.clear();
}

extern "C" __declspec(dllexport) void pilot_extension_tab_v1(
    int browser_id, uint64_t window, int index, int active, int pinned) {
  for (auto& [key, state] : Windows()) {
    if (key != window || index < 0) {
      state.tabs.erase(browser_id);
    }
  }
  auto* contents = index >= 0 ? NormalContents(browser_id) : nullptr;
  if (!contents) {
    return;
  }
  Window& state = Windows()[window];
  auto* session = sessions::SessionTabHelper::FromWebContents(contents);
  if (session && session->window_id() != state.id) {
    session->SetWindowID(state.id);
  }
  state.tabs[browser_id] = {contents->GetWeakPtr(), index, !!active, !!pinned};
}

using ItemCallback = void (*)(void*, const char*, const char*);
extern "C" __declspec(dllexport) void pilot_extension_actions_v1(
    int browser_id, void* context, ItemCallback item) {
  auto* contents = NormalContents(browser_id);
  if (!contents) {
    return;
  }
  auto* profile = contents->GetBrowserContext();
  auto* manager = ExtensionActionManager::Get(profile);
  for (const auto& extension : ExtensionRegistry::Get(profile)->enabled_extensions()) {
    if (!Manifest::IsComponentLocation(extension->location()) &&
        manager->GetExtensionAction(*extension)) {
      item(context, extension->id().c_str(), extension->name().c_str());
    }
  }
}

extern "C" __declspec(dllexport) void pilot_extension_click_v1(
    int browser_id, const char* id, void* context, ItemCallback popup) {
  auto* contents = NormalContents(browser_id);
  if (!contents) {
    return;
  }
  auto* profile = contents->GetBrowserContext();
  auto* extension = ExtensionRegistry::Get(profile)->enabled_extensions().GetByID(id);
  auto* action = extension ? ExtensionActionManager::Get(profile)->GetExtensionAction(*extension) : nullptr;
  auto* runner = ExtensionActionRunner::GetForWebContents(contents);
  if (!action || !runner) {
    return;
  }
  if (runner->RunAction(extension, true) == ExtensionAction::ShowAction::kShowPopup) {
    auto url = action->GetPopupUrl(ExtensionTabUtil::GetTabId(contents));
    if (url.SchemeIs(kExtensionScheme) && url.host() == id) {
      popup(context, url.spec().c_str(), extension->name().c_str());
    }
  }
}

using InstallCallback = void (*)(uint64_t, int, const char*);
extern "C" __declspec(dllexport) void pilot_extension_install_v1(
    int browser_id, const char* id, uint64_t window, InstallCallback done) {
  auto* contents = NormalContents(browser_id);
  if (!contents || !crx_file::id_util::IdIsValid(id)) {
    done(window, false, "Invalid Chrome Web Store item");
    return;
  }
  auto installer = base::MakeRefCounted<WebstoreInstallWithPrompt>(
      id, Profile::FromBrowserContext(contents->GetBrowserContext()), nullptr,
      base::BindOnce([](InstallCallback notify, uint64_t window, bool success,
                        const std::string& error, webstore_install::Result) {
        notify(window, success, error.c_str());
      }, done, window));
  installer->BeginInstall();
}

api::tabs::Tab Describe(ExtensionFunction* function, const Window& window,
                        const Tab& tab) {
  auto* contents = tab.contents.get();
  auto scrub = ExtensionTabUtil::GetScrubTabBehavior(
      function->extension(), function->source_context_type(), contents);
  auto result = ExtensionTabUtil::CreateTabObject(
      contents, scrub, function->extension(), nullptr, tab.index);
  result.index = tab.index;
  result.window_id = window.id.id();
  result.highlighted = result.selected = result.active = tab.active;
  result.pinned = tab.pinned;
  return result;
}

void AppendTabs(ExtensionFunction* function, const api::tabs::Query::Params::QueryInfo& query,
                const URLPatternSet& patterns, base::ListValue& result) {
  if (query.window_type != api::tabs::WindowType::kNone &&
      query.window_type != api::tabs::WindowType::kNormal) {
    return;
  }
  auto matches = [](auto filter, auto value) { return !filter || *filter == value; };
  for (const auto& [key, window] : Windows()) {
    if (!window.VisibleTo(function) ||
        !matches(query.current_window, window.focused) ||
        !matches(query.last_focused_window, window.focused) ||
        (query.window_id == extension_misc::kCurrentWindowId && !window.focused) ||
        (query.window_id.value_or(-1) >= 0 && *query.window_id != window.id.id())) {
      continue;
    }
    std::vector<api::tabs::Tab> matching;
    for (const auto& [browser_id, tab] : window.tabs) {
      if (!tab.contents || tab.contents->GetBrowserContext() != function->browser_context()) {
        continue;
      }
      // Build the permission-scrubbed object before matching URLs or titles.
      auto item = Describe(function, window, tab);
      if (!matches(query.index, item.index) || !matches(query.active, item.active) ||
          !matches(query.highlighted, item.highlighted) || !matches(query.pinned, item.pinned) ||
          !matches(query.audible, item.audible.value_or(false)) ||
          !matches(query.muted, item.muted_info && item.muted_info->muted) ||
          !matches(query.frozen, item.frozen) || !matches(query.discarded, item.discarded) ||
          !matches(query.auto_discardable, item.auto_discardable) ||
          !matches(query.group_id, item.group_id) ||
          !matches(query.split_view_id, item.split_view_id.value_or(-1)) ||
          (query.status != api::tabs::TabStatus::kNone && query.status != item.status) ||
          (query.title && (!item.title || !base::MatchPattern(*item.title, *query.title))) ||
          (!patterns.is_empty() && !(item.url && patterns.MatchesURL(GURL(*item.url))) &&
           !(item.pending_url && patterns.MatchesURL(GURL(*item.pending_url))))) {
        continue;
      }
      matching.push_back(std::move(item));
    }
    std::ranges::sort(matching, {}, &api::tabs::Tab::index);
    for (const auto& item : matching) {
      result.Append(item.ToValue());
    }
  }
}

base::ListValue WindowList(ExtensionFunction* function, int id, bool populate,
                           WindowController::TypeFilter types) {
  base::ListValue result;
  if (types != WindowController::kNoWindowFilter &&
      !(types & (1u << static_cast<unsigned>(api::windows::WindowType::kNormal)))) {
    return result;
  }
  for (const auto& [key, window] : Windows()) {
    if (!window.VisibleTo(function) || (id == extension_misc::kCurrentWindowId && !window.focused) ||
        (id >= 0 && id != window.id.id())) {
      continue;
    }
    base::DictValue object;
    object.Set("id", window.id.id());
    object.Set("focused", window.focused);
    object.Set("incognito", false);
    object.Set("type", "normal");
    object.Set("alwaysOnTop", false);
    if (populate) {
      api::tabs::Query::Params::QueryInfo query;
      query.window_id = window.id.id();
      base::ListValue tabs;
      AppendTabs(function, query, URLPatternSet(), tabs);
      object.Set("tabs", std::move(tabs));
    }
    result.Append(std::move(object));
  }
  return result;
}

}  // namespace extensions::pilot

namespace cef {

// Used only for download progress callbacks. Keep the request's original
// initiator and storage partition, including for extension service workers.
content::WebContents* GetPilotExtensionDownloadContents(
    content::BrowserContext* context) {
  content::WebContents* fallback = nullptr;
  for (const auto& [key, window] : extensions::pilot::Windows()) {
    if (window.private_mode) {
      continue;
    }
    for (const auto& [browser_id, tab] : window.tabs) {
      auto* contents = tab.contents.get();
      if (!contents || contents->GetBrowserContext() != context) {
        continue;
      }
      if (window.focused && tab.active) {
        return contents;
      }
      fallback = contents;
    }
  }
  return fallback;
}

}  // namespace cef
