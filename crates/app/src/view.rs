//! The window: the bar and rail around it, sidebar, page, side pane and what lies over them.

use ruck_plugins::Hook;
use ruck_slack::Id;
use rune::{Cx, El, PointerButton, PointerEvent, Spring, Tx, col, el, row, text};

use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::{Page, Pane, State, Tab};
use crate::theme::Mode;
use crate::ui::Look;
use crate::{
    activity, builder, canvas, channel_tabs, chrome, compose, composer, details, directory,
    documents, drafts, feedback, file_sections, files, handover, header, huddle, huddles_page,
    icons, later, lists, log, messages, overlay, own_theme, peek, plugin_ui, profile, search,
    settings, shortcuts, sidebar, sign_in, simple, switcher, theme, ui, unreads, windows,
    workflows,
};

type Scene = (&'static str, fn(&mut State));

/// States for `--scene NAME --snap FILE`, reached from a loaded workspace. Use `--mock --quiet`.
pub const SCENES: &[Scene] = &[
    ("main", |_| {}),
    ("connect-emoji", |s| {
        s.scene = Some(|s, tx| s.open_channel(&"C0006HARDWARE".into(), tx));
    }),
    ("design", |s| s.scene = Some(messages::scenes::design)),
    ("work-object", |s| s.scene = Some(messages::scenes::work)),
    ("video", |s| s.scene = Some(messages::scenes::video)),
    ("link-card", |s| s.scene = Some(messages::scenes::link)),
    ("hidden-person", |s| {
        s.scene = Some(messages::scenes::hidden);
    }),
    ("picked", |s| s.scene = Some(messages::scenes::picked)),
    ("light", |s| s.prefs.mode = Mode::Light),
    ("switcher", |s| s.scene = Some(switcher::open)),
    ("switcher-search", |s| {
        s.scene = Some(|s, tx| switcher::open_search(s, "deploy", tx));
    }),
    ("switcher-chips", |s| {
        s.scene = Some(|s, tx| {
            switcher::open_search(s, "in:#general from:me has:link longest thread", tx);
        });
    }),
    ("switcher-half", |s| {
        s.scene = Some(|s, tx| switcher::open_search(s, "from:@ada in:", tx));
    }),
    ("switcher-more", |s| s.scene = Some(switcher::scene)),
    ("search", |s| {
        s.scene = Some(|s, tx| search::open(s, "the", tx));
    }),
    ("search-threads", |s| {
        s.scene = Some(|s, tx| search::open(s, "3 times faster", tx));
    }),
    ("search-app", |s| {
        s.scene = Some(|s, tx| search::open(s, "weekly release", tx));
    }),
    ("search-more", |s| s.scene = Some(search::scene)),
    ("search-files", |s| {
        s.scene = Some(|s, tx| search::open_files(s, "a", tx));
    }),
    ("files-types", |s| s.scene = Some(files::scene)),
    ("search-idle", |s| {
        s.scene = Some(|s, tx| switcher::open_search(s, "", tx));
    }),
    ("search-empty", |s| {
        s.scene = Some(|s, tx| search::open(s, "zzzz", tx));
    }),
    ("browse", |s| s.scene = Some(directory::open)),
    ("people", |s| s.scene = Some(directory::open_people)),
    ("people-titles", |s| s.scene = Some(directory::scene)),
    ("groups", |s| s.scene = Some(directory::open_groups)),
    ("group", |s| {
        s.scene = Some(|s, tx| profile::group::open(s, &"S00DESIGN".into(), tx));
    }),
    ("external", |s| s.scene = Some(directory::open_external)),
    ("invitations", |s| {
        s.scene = Some(directory::open_invitations);
    }),
    ("details", |s| {
        s.scene = Some(|s, tx| details::open_here(s, details::Tab::About, tx));
    }),
    ("details-members", |s| {
        s.scene = Some(|s, tx| details::open_here(s, details::Tab::Members, tx));
    }),
    ("member-actions", |s| {
        s.scene = Some(|s, tx| details::open(s, &"C0004CODE".into(), details::Tab::Members, tx));
    }),
    ("details-tabs", |s| {
        s.scene = Some(|s, tx| details::open_here(s, details::Tab::Tabs, tx));
    }),
    ("details-apps", |s| {
        s.scene = Some(|s, tx| details::open_here(s, details::Tab::Integrations, tx));
    }),
    ("details-settings", |s| {
        s.scene = Some(|s, tx| details::open_here(s, details::Tab::Settings, tx));
    }),
    ("add-people", |s| {
        s.scene = Some(|s, tx| crate::invite::open_people(s, &"C0004CODE".into(), tx));
    }),
    ("dms", |s| {
        s.scene = Some(|s, tx| s.open_tab(Tab::Dms, tx));
    }),
    ("add-tab", |s| s.scene = Some(channel_tabs::add_menu)),
    ("folder", |s| {
        s.scene = Some(|s, tx| {
            let found = s
                .store()
                .channels()
                .find(|c| c.name == "ship")
                .map(|c| c.id.clone());
            let Some(ship) = found else { return };
            s.open_channel(&ship, tx);
            channel_tabs::show(s, channel_tabs::Tab::Folder("Bk00003".into()), tx);
        });
    }),
    ("add-folder", |s| s.scene = Some(channel_tabs::add_folder)),
    ("files", |s| {
        s.scene = Some(|s, tx| s.open_tab(Tab::Files, tx));
    }),
    ("org-chart", |s| {
        s.scene = Some(|s, tx| directory::open_org_chart(s, &"U0ME".into(), tx));
    }),
    ("org-chart-lead", |s| {
        s.scene = Some(|s, tx| {
            directory::open_org_chart(s, &"ULEO".into(), tx);
            s.open_profile(&"ULEO".into(), tx);
            tx.scroll_into_view("profile-org-chart");
        });
    }),
    ("files-bulk", |s| s.scene = Some(file_sections::scene)),
    ("channel-files", |s| {
        s.scene = Some(|s, tx| channel_tabs::show(s, channel_tabs::Tab::Files, tx));
    }),
    ("channel-pins", |s| {
        s.scene = Some(|s, tx| channel_tabs::show(s, channel_tabs::Tab::Pins, tx));
    }),
    ("app", |s| {
        s.scene = Some(|s, tx| s.open_channel(&"D0009DIRECT".into(), tx));
    }),
    ("app-home", |s| {
        s.scene = Some(|s, tx| {
            s.open_channel(&"D0009DIRECT".into(), tx);
            channel_tabs::show(s, channel_tabs::Tab::Home, tx);
        });
    }),
    ("create-channel", |s| {
        s.scene = Some(crate::create::open);
    }),
    ("create-channel-2", |s| s.scene = Some(crate::create::scene)),
    ("create-section", |s| {
        s.scene = Some(|s, tx| crate::sections::edit(s, None, Vec::new(), tx));
    }),
    ("sidebar-settings", |s| {
        s.scene = Some(crate::sections::open_settings);
    }),
    ("sidebar-edit", |s| {
        s.scene = Some(|s, _| {
            let ids = ["C0002RANDOM", "C0003SHIP"].map(ruck_slack::Id::new);
            s.sidebar.picked = Some(ids.into_iter().collect());
            s.sidebar.drawer = true;
        });
    }),
    ("mobile", |s| s.scene = Some(crate::mobile::open)),
    ("dms-menu", |s| {
        s.scene = Some(|s, tx| {
            s.open_tab(Tab::Dms, tx);
            crate::dms::menu(s, tx);
        });
    }),
    ("sweep", |s| s.scene = Some(crate::sweep::scene)),
    ("section-new", |s| {
        s.scene = Some(|s, tx| {
            crate::sections::edit(s, None, vec!["C0003SHIP".into()], tx);
            crate::sections::scene(s);
        });
    }),
    ("section-chats", |s| {
        s.scene = Some(|s, tx| {
            if let Some(own) = own_section(s) {
                crate::sections::manage(s, &own.id, tx);
            }
        });
    }),
    ("section-share", |s| {
        s.scene = Some(|s, tx| {
            if let Some(own) = own_section(s) {
                crate::section_share::open(s, &own, tx);
            }
        });
    }),
    ("activity", |s| {
        s.scene = Some(|s, tx| s.open_tab(Tab::Activity, tx));
    }),
    ("activity-more", |s| {
        s.scene = Some(activity::scene);
    }),
    ("later", |s| {
        s.scene = Some(|s, tx| s.open_tab(Tab::Later, tx));
    }),
    ("saved", |s| s.scene = Some(later::open_saved)),
    ("workflows", |s| {
        s.scene = Some(workflows::open);
    }),
    ("workflows-mine", |s| s.scene = Some(workflows::scene_mine)),
    ("apps", |s| s.scene = Some(workflows::open_apps)),
    ("channel-workflows", |s| {
        s.scene = Some(|s, tx| {
            s.open_channel(&"C0003SHIP".into(), tx);
            channel_tabs::show(s, channel_tabs::Tab::Workflows, tx);
        });
    }),
    ("add-workflow", |s| {
        s.scene = Some(|s, tx| {
            s.open_channel(&"C0003SHIP".into(), tx);
            workflows::add(s, tx);
        });
    }),
    ("workflow-details", |s| s.scene = Some(workflows::scene)),
    ("workflow-form", |s| {
        s.scene = Some(|s, tx| start_workflow(s, "Ft0BUGREPORT", tx));
    }),
    ("workflow-consent", |s| {
        s.scene = Some(|s, tx| start_workflow(s, "Ft0SUMMARY00", tx));
    }),
    ("workflow-new", |s| s.scene = Some(builder::create)),
    ("workflow-builder", |s| {
        s.scene = Some(|s, tx| builder::open(s, "Wf0GOODMORNING", tx));
    }),
    ("workflow-runs", |s| {
        s.scene = Some(|s, tx| builder::runs::open(s, "Wf0GOODMORNING", tx));
    }),
    ("compose", |s| {
        s.scene = Some(compose::open);
    }),
    ("drafts", |s| {
        s.scene = Some(drafts::open);
    }),
    ("unreads", |s| {
        s.scene = Some(unreads::open);
    }),
    ("channel-menu", |s| {
        s.scene = Some(|s, tx| {
            let id = here(s);
            crate::menus::open(s, crate::menus::Target::Channel(id), [140.0, 170.0], tx);
        });
    }),
    ("notifications", |s| {
        s.scene = Some(|s, tx| {
            let id = here(s);
            header::notify_menu(s, &id, tx);
        });
    }),
    ("posting", |s| {
        s.scene = Some(|s, tx| {
            details::open(s, &"C0003SHIP".into(), details::Tab::Settings, tx);
            crate::channel_admin::open(s, crate::channel_admin::Window::Posting, tx);
        });
    }),
    ("managers", |s| {
        s.scene = Some(|s, tx| {
            details::open(s, &"C0003SHIP".into(), details::Tab::About, tx);
            crate::channel_admin::open(s, crate::channel_admin::Window::Managers, tx);
        });
    }),
    ("channel-email", |s| {
        s.scene = Some(|s, tx| {
            details::open_here(s, details::Tab::About, tx);
            crate::channel_admin::open(s, crate::channel_admin::Window::Email, tx);
        });
    }),
    ("notify-options", |s| {
        s.scene = Some(|s, _| s.overlay = Some(Overlay::Notifications(here(s), true)));
    }),
    ("sign-in", |s| {
        s.scene = Some(|s, _| s.sign_in = sign_in::Ui::more());
    }),
    ("sign-in-cookie", |s| {
        s.scene = Some(|s, _| sign_in::scene(s, 0));
    }),
    ("sign-in-waits", |s| {
        s.scene = Some(|s, _| sign_in::scene(s, 1));
    }),
    ("sign-in-other-app", |s| {
        s.scene = Some(|s, _| sign_in::scene(s, 2));
    }),
    ("sign-in-question", |s| {
        s.scene = Some(|s, _| sign_in::scene(s, 3));
    }),
    ("account", |s| {
        s.scene = Some(chrome::open_account_menu);
    }),
    ("workspace-menu", |s| {
        s.scene = Some(chrome::open_workspace_menu);
    }),
    ("app-menu", |s| {
        s.scene = Some(|s, tx| {
            crate::menubar::open(s, tx);
            crate::menus::pick(s, "File", tx);
        });
    }),
    ("downloads", |s| {
        s.scene = Some(crate::downloads::example);
    }),
    ("more", |s| {
        let hidden = r#"{"unified-files":false,"platform":false}"#;
        s.store_mut().set_pref("tab_rail_customization", hidden);
        s.scene = Some(chrome::open_more_menu);
    }),
    ("focus-mode", |s| s.scene = Some(crate::focus::toggle)),
    ("create", |s| s.scene = Some(chrome::open_create_menu)),
    ("invite", |s| s.scene = Some(crate::invite::open)),
    ("invite-guest", |s| {
        s.scene = Some(|s, tx| crate::invite::scene(s, false, tx));
    }),
    ("invite-link", |s| {
        s.scene = Some(|s, tx| crate::invite::scene(s, true, tx));
    }),
    ("history", |s| {
        s.scene = Some(|s, _| s.overlay = Some(Overlay::History));
    }),
    ("section-menu", |s| {
        s.scene = Some(|s, tx| {
            if let Some(own) = own_section(s) {
                crate::sections::open_menu(s, &own.id, [215.0, 204.0], tx);
            }
        });
    }),
    ("unpin", |s| {
        s.scene = Some(|s, _| {
            let Some(channel) = s.here() else { return };
            let newest = s.store().newest(&channel).map(|message| message.ts);
            if let Some(ts) = newest {
                overlay::push(s, Overlay::Unpin(channel, ts));
            }
        });
    }),
    ("workspaces", |s| {
        s.scene = Some(|s, _| s.overlay = Some(Overlay::Switch));
    }),
    ("workspaces-two", |s| {
        s.scene = Some(|s, tx| {
            second_account(s, tx);
            s.overlay = Some(Overlay::Switch);
        });
    }),
    ("account-two", |s| {
        s.scene = Some(|s, tx| {
            second_account(s, tx);
            chrome::open_account_menu(s, tx);
        });
    }),
    ("workspace-menu-two", |s| {
        s.scene = Some(|s, tx| {
            second_account(s, tx);
            chrome::open_workspace_menu(s, tx);
        });
    }),
    ("sign-in-account", |s| {
        s.scene = Some(|s, _| {
            let address = s
                .link
                .session
                .as_ref()
                .map(|session| session.base_url.clone())
                .unwrap_or_default();
            s.sign_in = sign_in::Ui::account(&address);
        });
    }),
    ("shortcuts", |s| {
        s.scene = Some(shortcuts::toggle);
    }),
    ("canvas", |s| {
        s.scene = Some(|s, tx| canvas::open_page(s, &canvas::first(s), tx));
    }),
    ("canvas-tab", |s| {
        s.scene = Some(|s, tx| {
            s.open_channel(&"C0004CODE".into(), tx);
            let id = canvas::first(s);
            channel_tabs::show(s, channel_tabs::Tab::Canvas(id), tx);
        });
    }),
    ("canvas-comments", |s| {
        s.scene = Some(canvas::scenes::threads);
    }),
    ("canvas-thread", |s| s.scene = Some(canvas::scenes::thread)),
    ("canvas-boxes", |s| s.scene = Some(canvas::scenes::boxes)),
    ("canvas-versions", |s| {
        s.scene = Some(canvas::scenes::versions);
    }),
    ("canvas-share", |s| s.scene = Some(canvas::scenes::share)),
    ("canvas-pick", |s| {
        s.scene = Some(documents::existing::scene);
    }),
    ("canvas-pick-share", |s| {
        s.scene = Some(documents::existing::share_scene);
    }),
    ("canvas-templates", |s| {
        s.scene = Some(canvas::scenes::templates);
    }),
    ("canvas-selection", |s| {
        s.scene = Some(canvas::scenes::selection);
    }),
    ("split", |s| {
        s.scene = Some(|s, tx| s.open_split(Pane::Channel("C0003SHIP".into()), tx));
    }),
    ("split-pane", |s| {
        s.scene = Some(|s, tx| {
            messages::scenes::thread(s, tx);
            s.open_split(Pane::Channel("C0003SHIP".into()), tx);
        });
    }),
    ("split-thread", |s| {
        s.scene = Some(|s, tx| {
            messages::scenes::thread(s, tx);
            if let Some(thread) = s.pane.take() {
                s.open_split(Pane::Channel("C0003SHIP".into()), tx);
                s.open_split(thread, tx);
            }
        });
    }),
    ("canvas-pane", |s| {
        s.scene = Some(|s, tx| canvas::open(s, &canvas::first(s), tx));
    }),
    ("profile", |s| {
        s.scene = Some(|s, tx| s.open_profile(&"UROSA".into(), tx));
    }),
    ("profile-app", |s| {
        s.scene = Some(|s, tx| s.open_profile(&"UDEPLOY".into(), tx));
    }),
    ("profile-own", |s| {
        s.scene = Some(|s, tx| {
            let me = s.store().me.clone();
            s.open_profile(&me, tx);
        });
    }),
    ("help", |s| s.scene = Some(crate::help::toggle)),
    ("welcome", |s| s.scene = Some(settings::welcome::open)),
    ("feedback", |s| s.scene = Some(feedback::scene)),
    ("feedback-light", |s| {
        s.prefs.mode = Mode::Light;
        s.scene = Some(feedback::scene);
    }),
    ("feedback-many", |s| s.scene = Some(feedback::scene_many)),
    ("feedback-request", |s| {
        s.scene = Some(feedback::scene_request);
    }),
    ("feedback-pick", |s| s.scene = Some(feedback::open)),
    ("profile-edit", |s| s.scene = Some(profile::open_edit)),
    ("video-clip", |s| s.scene = Some(composer::film::open_here)),
    ("status", |s| s.scene = Some(profile::open_status)),
    ("list", |s| s.scene = Some(lists::scenes::table)),
    ("list-board", |s| s.scene = Some(lists::scenes::board)),
    ("list-groups", |s| s.scene = Some(lists::scenes::groups)),
    ("list-item", |s| s.scene = Some(lists::scenes::item)),
    ("list-comments", |s| s.scene = Some(lists::scenes::comments)),
    ("list-views", |s| s.scene = Some(lists::scenes::views)),
    ("list-filters", |s| s.scene = Some(lists::scenes::filters)),
    ("list-filter", |s| s.scene = Some(lists::scenes::filter)),
    ("list-field", |s| s.scene = Some(lists::scenes::field)),
    ("list-column-menu", |s| {
        s.scene = Some(lists::scenes::column_menu);
    }),
    ("list-new-view", |s| s.scene = Some(lists::scenes::new_view)),
    ("list-sorts", |s| s.scene = Some(lists::scenes::sorts)),
    ("list-hide", |s| s.scene = Some(lists::scenes::hide)),
    ("list-group", |s| s.scene = Some(lists::scenes::group)),
    ("list-menu", |s| s.scene = Some(lists::scenes::menu)),
    ("list-item-menu", |s| {
        s.scene = Some(lists::scenes::item_menu);
    }),
    ("list-archive", |s| s.scene = Some(lists::scenes::archive)),
    ("list-history", |s| s.scene = Some(lists::scenes::history)),
    ("list-old", |s| s.scene = Some(lists::scenes::old)),
    ("list-restore", |s| s.scene = Some(lists::scenes::restore)),
    ("list-item-history", |s| {
        s.scene = Some(lists::scenes::item_history);
    }),
    ("list-details", |s| s.scene = Some(lists::scenes::details)),
    ("list-files", |s| s.scene = Some(lists::scenes::files)),
    ("list-templates", |s| {
        s.scene = Some(lists::scenes::templates);
    }),
    ("list-keep", |s| s.scene = Some(lists::scenes::keep)),
    ("list-import", |s| s.scene = Some(lists::scenes::import)),
    ("list-select", |s| s.scene = Some(lists::scenes::select)),
    ("list-text", |s| s.scene = Some(lists::scenes::text)),
    ("list-todo", |s| s.scene = Some(lists::scenes::todo)),
    ("huddle-lobby", |s| s.scene = Some(huddle::scenes::lobby)),
    ("huddle-lobby-camera", |s| {
        s.scene = Some(huddle::scenes::lobby_camera);
    }),
    ("huddle", |s| s.scene = Some(huddle::scenes::plain)),
    ("huddle-thread", |s| s.scene = Some(huddle::scenes::thread)),
    ("huddle-window", |s| s.scene = Some(huddle::scenes::window)),
    ("huddle-outside", |s| {
        s.scene = Some(huddle::scenes::outside);
    }),
    ("huddle-outside-end", |s| {
        s.scene = Some(huddle::scenes::outside_end);
    }),
    ("huddle-outside-remove", |s| {
        s.scene = Some(huddle::scenes::outside_remove);
    }),
    ("huddle-light", |s| {
        s.prefs.mode = Mode::Light;
        s.scene = Some(huddle::scenes::window);
    }),
    ("huddle-activity", |s| {
        s.scene = Some(huddle::scenes::activity);
    }),
    ("huddles", |s| s.scene = Some(huddles_page::open)),
    ("huddles-start", |s| {
        s.scene = Some(|s, tx| {
            huddles_page::open(s, tx);
            huddles_page::open_start(s, tx);
        });
    }),
    ("huddles-menu", |s| {
        s.scene = Some(huddles_page::scenes::menu)
    }),
    ("huddles-people", |s| {
        s.scene = Some(huddles_page::scenes::people)
    }),
    ("huddles-topic", |s| {
        s.scene = Some(huddles_page::scenes::topic)
    }),
    ("huddles-live", |s| {
        s.scene = Some(huddles_page::scenes::live)
    }),
    ("huddles-none", |s| {
        s.scene = Some(huddles_page::scenes::none)
    }),
    ("huddles-light", |s| {
        s.prefs.mode = Mode::Light;
        s.scene = Some(huddles_page::open);
    }),
    ("huddle-marks", |s| s.scene = Some(huddle::scenes::marks)),
    ("huddle-stickers", |s| {
        s.scene = Some(huddle::scenes::stickers);
    }),
    ("huddle-people", |s| s.scene = Some(huddle::scenes::people)),
    ("huddle-health", |s| s.scene = Some(huddle::scenes::health)),
    ("huddle-health-network", |s| {
        s.scene = Some(huddle::scenes::network)
    }),
    ("huddle-health-system", |s| {
        s.scene = Some(huddle::scenes::system)
    }),
    ("huddle-health-devices", |s| {
        s.scene = Some(huddle::scenes::devices)
    }),
    ("huddle-audio-only", |s| {
        s.scene = Some(huddle::scenes::audio_only)
    }),
    ("huddle-gifs", |s| s.scene = Some(huddle::scenes::gifs)),
    ("huddle-themes", |s| s.scene = Some(huddle::scenes::themes)),
    ("huddle-background", |s| {
        s.scene = Some(huddle::scenes::scenery)
    }),
    ("huddle-effects", |s| {
        s.scene = Some(huddle::scenes::effects)
    }),
    ("huddle-confetti", |s| {
        s.scene = Some(huddle::scenes::confetti)
    }),
    ("huddle-more", |s| s.scene = Some(huddle::scenes::more)),
    ("huddle-audio", |s| s.scene = Some(huddle::scenes::audio)),
    ("huddle-cameras", |s| {
        s.scene = Some(huddle::scenes::cameras);
    }),
    ("huddle-camera", |s| s.scene = Some(huddle::scenes::camera)),
    ("huddle-camera-missing", |s| {
        s.scene = Some(huddle::scenes::camera_missing);
    }),
    ("huddle-feedback", |s| {
        s.scene = Some(huddle::scenes::report)
    }),
    ("huddle-feedback-pick", |s| {
        s.scene = Some(huddle::scenes::report_pick);
    }),
    ("huddle-no-camera", |s| {
        s.scene = Some(huddle::scenes::no_camera);
    }),
    ("huddle-forbidden-camera", |s| {
        s.scene = Some(huddle::scenes::forbidden_camera);
    }),
    ("huddle-preferences", |s| {
        s.scene = Some(huddle::scenes::preferences);
    }),
    ("huddle-share", |s| s.scene = Some(huddle::scenes::share)),
    ("huddle-draw", |s| s.scene = Some(huddle::scenes::draw)),
    ("huddle-sharing", |s| {
        s.scene = Some(huddle::scenes::sharing);
    }),
    ("huddle-away", |s| s.scene = Some(huddle::scenes::away)),
    ("huddle-away-bar", |s| {
        s.scene = Some(huddle::scenes::away_bar);
    }),
    ("huddle-invite", |s| s.scene = Some(huddle::scenes::invite)),
    ("lines", |s| s.scene = Some(messages::scenes::lines)),
    ("todos", |s| s.scene = Some(messages::scenes::todos)),
    ("thread-find", |s| {
        s.scene = Some(messages::scenes::thread_find);
    }),
    ("thread", |s| s.scene = Some(messages::scenes::thread)),
    ("thread-private", |s| {
        s.scene = Some(messages::scenes::private_thread);
    }),
    ("thread-moderation", |s| {
        s.scene = Some(messages::scenes::moderation);
    }),
    ("thread-paused", |s| {
        s.scene = Some(messages::scenes::paused_thread);
    }),
    ("side-threads", |s| {
        s.scene = Some(crate::side_threads::scene);
    }),
    ("threads", |s| {
        s.scene = Some(|s, tx| s.open_threads(tx));
    }),
    ("picture", |s| s.scene = Some(messages::scenes::picture)),
    ("picture-video", |s| {
        s.scene = Some(messages::scenes::picture_video);
    }),
    ("picture-light", |s| {
        s.prefs.mode = Mode::Light;
        s.scene = Some(messages::scenes::picture_thread);
    }),
    ("picture-thread", |s| {
        s.scene = Some(messages::scenes::picture_thread);
    }),
    ("edit", |s| s.scene = Some(messages::scenes::edit)),
    ("text-file", |s| {
        s.scene = Some(messages::scenes::text_file);
    }),
    ("dates", |s| s.scene = Some(messages::scenes::dates)),
    ("compact", |s| {
        s.scene = Some(|s, _| {
            settings::set(s, "messages_theme", "dense");
            settings::set(s, "ia4_compact_mode", "true");
            settings::set(s, "show_sidebar_avatars", "true");
            settings::set(s, "display_real_names_override", "1");
        });
    }),
    ("preferences", |s| {
        s.scene = Some(|s, _| settings::open(s, "Notifications"));
    }),
    ("preferences-vip", |s| {
        s.scene = Some(|s, _| settings::open(s, "VIP"));
    }),
    ("preferences-navigation", |s| {
        s.scene = Some(|s, _| settings::open(s, "Navigation"));
    }),
    ("preferences-home", |s| {
        s.scene = Some(|s, _| settings::open(s, "Home"));
    }),
    ("preferences-appearance", |s| {
        s.scene = Some(|s, _| settings::open(s, "Appearance"));
    }),
    ("preferences-theme", |s| {
        s.scene = Some(|s, _| {
            let theme = own_theme::Theme::import("#124426, #350D36, #EEB317, #392104");
            s.prefs.sidebar_theme = theme.map_or_else(String::new, |t| t.save());
            settings::open(s, "Appearance");
        });
    }),
    ("simple", |s| {
        s.scene = Some(|s, _| s.prefs.simple = true);
    }),
    ("simple-tabs", |s| {
        s.scene = Some(|s, tx| {
            simple::start(s, tx);
            s.overlay = None;
        });
    }),
    ("peek", |s| {
        s.scene = Some(|s, tx| peek::hover(s, Tab::Dms, true, tx));
    }),
    ("simple-tour", |s| s.scene = Some(simple::start)),
    ("simple-list", |s| {
        s.scene = Some(|s, tx| {
            s.prefs.simple = true;
            s.open_tab(Tab::Home, tx);
        });
    }),
    ("preferences-messages", |s| {
        s.scene = Some(|s, _| settings::open(s, "Messages & media"));
    }),
    ("preferences-accessibility", |s| {
        s.scene = Some(|s, _| settings::open(s, "Accessibility"));
    }),
    ("preferences-mark", |s| {
        s.scene = Some(|s, _| settings::open(s, "Mark as read"));
    }),
    ("preferences-audio", |s| {
        s.scene = Some(|s, _| settings::open(s, "Audio & video"));
    }),
    ("preferences-audio-test", |s| {
        s.scene = Some(settings::test_devices);
    }),
    ("preferences-verbosity", |s| {
        s.scene = Some(|s, tx| {
            settings::open(s, "Accessibility");
            tx.scroll_into_view("verbosity-reset");
        });
    }),
    ("preferences-accounts", |s| {
        s.scene = Some(|s, tx| {
            settings::open(s, "Connected accounts");
            tx.instant();
            let window = settings::Account::App("ASHEETS".into());
            overlay::push(s, overlay::Overlay::Account(window));
        });
    }),
    ("preferences-connected", |s| {
        s.scene = Some(|s, _| settings::open(s, "Connected accounts"));
    }),
    ("preferences-privacy", |s| {
        s.scene = Some(|s, _| settings::open(s, "Privacy & visibility"));
    }),
    ("preferences-language", |s| {
        s.scene = Some(|s, _| settings::open(s, "Language & region"));
    }),
    ("preferences-advanced", |s| {
        s.scene = Some(|s, _| settings::open(s, "Advanced"));
    }),
    ("preferences-plugins", |s| {
        s.scene = Some(|s, _| settings::open(s, "Plugins"));
    }),
    ("preferences-ruck", |s| {
        s.scene = Some(|s, _| settings::open(s, "Ruck"));
    }),
    ("preferences-ruck-custom", |s| {
        s.scene = Some(settings::custom_privacy);
    }),
    ("preferences-plugin", |s| {
        s.scene = Some(|s, _| settings::open_plugin(s, "Nicknames"));
    }),
    ("preferences-plugin-add", |s| {
        s.scene = Some(|s, _| settings::add_plugin_scene(s, false));
    }),
    ("preferences-plugin-review", |s| {
        s.scene = Some(|s, _| settings::add_plugin_scene(s, true));
    }),
    ("whats-new-button", |s| {
        s.scene = Some(|s, _| crate::whats_new::sample(s));
    }),
    ("whats-new", |s| {
        s.scene = Some(|s, _| {
            crate::whats_new::sample(s);
            crate::whats_new::open(s);
        });
    }),
    ("message-shortcuts", |s| {
        s.scene = Some(crate::blocks::shortcuts::scene)
    }),
    ("handover", |s| s.scene = Some(handover::scene)),
    ("update", |s| s.scene = Some(|s, _| s.update_ready = true)),
    ("offline", |s| {
        s.scene = Some(|s, _| s.link.offline = true);
    }),
];

/// Signs a second account of the test workspace in beside the first, for scenes with two accounts.
fn second_account(s: &mut State, tx: &mut Tx) {
    let (team, me) = (s.store().team.clone(), s.store().me.clone());
    let Some(session) = s.link.session.clone() else {
        return;
    };
    s.prefs.seen_welcome = true;
    let id = s.workspaces.id_for(&team.id, &me);
    s.workspaces.put(crate::persist::Workspace {
        id,
        name: team.name.clone(),
        icon: team.icon.clone(),
        session: session.clone(),
        user: Some(me),
    });
    let second = ruck_slack::client::Session {
        base_url: session.base_url,
        token: ruck_mock::Mock::token("UADA"),
        cookie: ruck_mock::Mock::cookie("UADA"),
        ..Default::default()
    };
    s.set_aside(tx);
    s.connect(second, true);
    s.settle(tx);
}

/// The open conversation, for the scenes.
/// The first section that the user made.
fn own_section(s: &State) -> Option<ruck_slack::store::SidebarSection> {
    let sections = s.store().sidebar();
    sections.into_iter().find(|one| one.kind == "standard")
}

fn here(s: &State) -> ruck_slack::Id {
    s.shared.open.borrow().channel.clone().unwrap_or_default()
}

/// The least width in which a page is still useful beside the side pane.
const MIN_PAGE: f32 = 360.0;
/// The same beside the split card, and the least width of that card.
const MIN_CARD: f32 = 346.0;
/// What is between the two cards.
const GAP: f32 = 4.0;

/// What the side pane holds.
pub fn pane(s: &State, pane: &Pane, cx: &mut Cx<State>) -> El {
    match pane {
        Pane::Channel(id) => channel(s, id, col().w_full().h_full().min_h(0.0), cx),
        Pane::Thread { channel, root } => {
            let thread = messages::thread::view(s, channel, *root, cx);
            composer::drop_zone(s, thread, channel, Some(*root))
        }
        Pane::Profile(user) => profile::view(s, user, cx),
        Pane::Group(id) => profile::group::view(s, id),
        Pane::Canvas(id) => canvas::pane(s, id, cx),
        Pane::Shortcuts => shortcuts::view(s),
        Pane::Help => crate::help::view(s),
        Pane::Comments(id) => canvas::comments::pane(s, id),
        Pane::Versions(id) if lists::is_here(s, id) => lists::history::pane(s, id),
        Pane::Versions(id) => documents::history::pane(s, id),
        Pane::List(id) => lists::list_pane(s, id, cx),
        Pane::Item { list, record } => lists::pane(s, list, record, cx),
        Pane::Edits { list, record } => lists::item_history(s, list, record),
        Pane::Todo(id) => later::pane(s, id.as_deref()),
    }
}

/// Picks the dark or the light colours for the view that comes next.
pub fn set_mode(s: &State, cx: &Cx<State>) {
    theme::set_light(match s.prefs.mode {
        Mode::Dark => false,
        Mode::Light => true,
        Mode::System => !cx.env().system_dark,
    });
    theme::set_focus(crate::focus::is_on(s));
}

/// Draws a window. As in Slack, what changes shows at once: Rune fades each element in and out
/// and fades each color until it is told not to.
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let start = std::time::Instant::now();
    let view = draw(s, cx);
    log::drew(s, start.elapsed());
    view.children(handover::view(s, cx))
        .on_any_press(|_: &mut State, button, at, tx: &mut Tx| log::press(button, at, tx))
        .on_button(crate::keys::on_button)
        .motion(Spring::NONE)
        .hover_motion_within(Spring::NONE, Spring::NONE)
        .instant_changes()
}

fn draw(s: &State, cx: &mut Cx<State>) -> El {
    cx.zoom(simple::zoom(s));
    if huddle::is_window(s, cx) {
        return huddle::window_view(s, cx);
    }
    s.window.set(cx.window_size());
    if windows::is_here(s, cx) {
        return windows::draw(s, cx);
    }
    s.full_screen.set(cx.is_full_screen());
    set_mode(s, cx);
    s.started.viewed(s, cx);
    plugin_ui::sync(s, cx.window_size());
    let root = el()
        .key("root")
        .w_full()
        .h_full()
        .child(settings::backdrop(s, cx.window_size()));
    if s.engine.is_none() && s.handover.is_none() || s.sign_in.open {
        let root = root.child(sign_in::view(s, cx));
        return root.children(feedback::view(s, cx));
    }
    log::look(s);
    sidebar::measure(s, cx);
    if s.prefs.simple {
        let shell = simple::view(s, cx);
        return over(s, root.child(shell), cx);
    }
    let split = (!s.split.is_empty()).then(|| split_width(s, cx));
    let room = cx.window_width() - chrome::RAIL - 4.0;
    // The split card takes its room from the page and the side pane.
    let room = split.map_or(room, |split| room - split - GAP - sidebar::docked_width(s));
    let window = cx.window_width() - chrome::RAIL - 4.0;
    let page_width = room.min(window - sidebar::docked_width(s));
    // The first width is Slack's: under a channel's header a part of the page, else of the window.
    let first = match s.page {
        Page::Channel(_) => page_width * 0.4,
        _ => window * 0.3,
    };
    let pane_width = pane_width(s, first, room);
    let pane_alone = s.pane.is_some() && room - pane_width < MIN_PAGE;
    let split_alone = split.is_some() && room < MIN_CARD;
    let beside = if s.pane.is_some() && !pane_alone {
        pane_width
    } else {
        0.0
    };
    s.card_width[0].set(page_width - beside);
    s.card_width[2].set(if pane_alone { page_width } else { pane_width });
    if let Some(split) = split {
        s.card_width[1].set(if split_alone {
            cx.window_width() - chrome::RAIL - 4.0 - sidebar::docked_width(s)
        } else {
            split
        });
    }
    s.pane_alone.set(pane_alone);
    let wide = is_wide(s).then(|| wide_page(s, page_width, cx));
    let split_card = split.map(|width| split_card(s, (!split_alone).then_some(width), cx));
    let main = (wide.is_none() && !split_alone)
        .then(|| s.draw(false, || main(s, pane_width, pane_alone, cx)));
    let panes = row().key("panes");
    let panes = if split_alone {
        panes
    } else {
        panes.grow(1.0).shrink()
    };
    let panes = panes
        .h_full()
        .min_h(0.0)
        .radius(theme::card_radius())
        .clip_rounded(theme::card_radius())
        .border(if theme::is_light() { 0.0 } else { 1.0 }, theme::border())
        .fill(theme::bg())
        .children(sidebar::docked(s))
        .children(main)
        .children(wide)
        .on_focus_within_change(|s: &mut State, on, _: &mut Tx| {
            if on {
                s.enter_card(false);
            }
        });
    // Alone, the split card needs the main one only for the sidebar.
    let panes = (!split_alone || sidebar::is_docked(s)).then_some(panes);
    let root = root.child(
        col()
            .key("shell")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(chrome::top(s, cx))
            .child(
                row()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .pr(4.0)
                    .pb(4.0)
                    .child(chrome::rail(s))
                    .children(panes)
                    .children(split_card)
                    .children(drop_place(s, cx)),
            )
            .children(huddle::bar(s)),
    );
    let root = root.children(sidebar::drawer(s));
    let root = over(s, root, cx);
    s.started.drawn(s);
    root
}

/// Whether the list of the tab fills the page, in place of the sidebar.
pub fn is_wide(s: &State) -> bool {
    let listed = matches!(s.tab, Tab::Activity | Tab::Later);
    listed && !s.prefs.simple && !s.in_window() && s.page != Page::Search
}

/// A list with a title over the whole card. What the user opened in it stands at its right.
fn wide_page(s: &State, room: f32, cx: &mut Cx<State>) -> El {
    let open = s.pane.is_some() || s.page != Page::Blank;
    let share = s.prefs.beside_list.clamp(0.25, 0.75);
    let right = (room * share).round();
    let alone = open && (room - right).min(right) < MIN_CARD;
    let right = if alone { room } else { right };
    s.card_width[0].set(right);
    s.card_width[2].set(right);
    // A thread that the user opened in the channel leads back to it.
    s.pane_alone.set(s.pane.is_some() && s.page != Page::Blank);
    s.activity.width.set(if open { room - right } else { room });
    let content = open.then(|| {
        s.draw(false, || match &s.pane {
            Some(pane) => self::pane(s, pane, cx),
            None => page(s, cx),
        })
    });
    let edge = chrome::edge(
        "wide-edge",
        "Width of the conversation",
        -1.0,
        |s| s.card_width[0].get(),
        |s, width| {
            let room = s.card_width[0].get() + s.activity.width.get();
            s.prefs.beside_list = (width / room.max(1.0)).clamp(0.25, 0.75);
        },
    );
    let place = content.map(|content| {
        let place = el()
            .key("pane")
            .h_full()
            .min_h(0.0)
            .w(right)
            .child(content.w_full());
        if alone {
            return place;
        }
        place
            .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
            .child(edge.pin(Some(-4.0), Some(0.0), None, Some(0.0)))
    });
    col()
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .children((!alone).then(|| match s.tab {
            Tab::Later => later::top(s),
            _ => activity::top(s),
        }))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .children((!alone).then(|| {
                    let side = match s.tab {
                        Tab::Later => later::side(s),
                        _ => activity::side(s),
                    };
                    side.flex_basis(0.0).min_w(0.0).h_full()
                }))
                .children(place),
        )
}

/// The page and the side pane. The header of a channel is over both, as in Slack.
pub fn main(s: &State, pane_width: f32, alone: bool, cx: &mut Cx<State>) -> El {
    let head = match &s.page {
        Page::Channel(id) if !alone => Some(header::view(s, id)),
        _ => None,
    };
    let page = (!alone).then(|| match &s.page {
        Page::Channel(id) => conversation(s, id, page_box(s), cx),
        _ => page(s, cx),
    });
    let pane = side(s, pane_width, alone, cx);
    let body = row().key("body").w_full().grow(1.0).min_h(0.0);
    col()
        .key("main")
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .children(head)
        .child(body.children(page).children(pane))
}

/// The pane at the right of the page. Alone, it takes the place of the page.
fn side(s: &State, width: f32, alone: bool, cx: &mut Cx<State>) -> Option<El> {
    let content = s
        .pane
        .as_ref()
        .map(|pane| s.draw(false, || self::pane(s, pane, cx)))?;
    let place = el()
        .key("pane")
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .child(content.w_full());
    if alone {
        return Some(place.grow(1.0).shrink());
    }
    let edge = chrome::edge(
        "pane-edge",
        "Side pane width",
        -1.0,
        |s| s.card_width[2].get(),
        |s, width| s.prefs.pane_width = Some(width.clamp(300.0, 1000.0).round()),
    );
    let place = place
        .w(width)
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
        .child(edge.pin(Some(-4.0), Some(0.0), None, Some(0.0)));
    Some(place)
}

/// The width of the side pane in this room, or its first width when the user never changed it.
pub fn pane_width(s: &State, first: f32, room: f32) -> f32 {
    let width = s.prefs.pane_width.unwrap_or(first.round());
    width.clamp(300.0, (room * 0.6).max(300.0))
}

/// The width of the split card, or the one that it will have. The defaults are those of Slack's client.
fn split_width(s: &State, cx: &Cx<State>) -> f32 {
    let window = cx.window_width();
    let room = window - chrome::RAIL - 4.0 - sidebar::docked_width(s) - GAP;
    let own = s.prefs.split_width.unwrap_or(if window < 1200.0 {
        room / 2.0
    } else {
        window * 0.3 - 26.0
    });
    own.min(room - MIN_CARD).max(MIN_CARD).round()
}

/// The card at the right that keeps what it shows while the user goes elsewhere. Without a width
/// it takes all the room.
fn split_card(s: &State, width: Option<f32>, cx: &mut Cx<State>) -> El {
    let content = s
        .split
        .last()
        .map(|pane| s.draw(true, || self::pane(s, pane, cx)));
    let card = el()
        .key("split")
        .role("region")
        .label("Split view")
        .h_full()
        .min_h(0.0);
    let inner = el()
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(theme::card_radius())
        .clip_rounded(theme::card_radius())
        .border(if theme::is_light() { 0.0 } else { 1.0 }, theme::border())
        .fill(theme::bg())
        .children(content.map(El::w_full));
    let card = card
        .child(inner)
        .on_any_press(
            |s: &mut State, _: PointerButton, at: PointerEvent, _: &mut Tx| {
                // What hangs over the cards belongs to the one that it was opened from.
                if s.overlay.is_none() && !profile::is_over_card(s) {
                    let inside = at.x >= 0.0 && at.y >= 0.0 && at.x <= at.w && at.y <= at.h;
                    s.enter_card(inside);
                }
            },
        )
        .on_focus_within_change(|s: &mut State, on, _: &mut Tx| {
            if on {
                s.enter_card(true);
            }
        });
    let Some(width) = width else {
        return card.grow(1.0).shrink();
    };
    let edge = chrome::edge(
        "split-edge",
        "Split view width",
        -1.0,
        |s| s.card_width[1].get(),
        |s, width| s.prefs.split_width = Some(width.clamp(MIN_CARD, 1200.0).round()),
    );
    card.w(width)
        .ml(GAP)
        .child(edge.pin(Some(-6.0), Some(0.0), None, Some(0.0)))
}

/// Where a channel from the sidebar can be dropped to open it in the split card. It is a strip at
/// the edge until the pointer comes there, or it covers the open split card.
fn drop_place(s: &State, cx: &Cx<State>) -> Option<El> {
    if !cx.is_app_dragging() || s.sidebar.dragging.is_none() {
        return None;
    }
    let open = !s.split.is_empty();
    let wide = open || s.split_over;
    let width = match (open, wide) {
        (true, _) => s.card_width[1].get(),
        (_, true) => split_width(s, cx),
        _ => 40.0,
    };
    let words = if open {
        "Replace split view"
    } else {
        "Open in split view"
    };
    let ink = theme::link();
    let mark = col()
        .center()
        .gap(4.0)
        .child(Icon::Split.el(24.0, ink))
        .children(wide.then(|| text(words).font(theme::BODY_BOLD).color(ink)));
    let place = el()
        .key("split-drop")
        .label(words)
        .center()
        .w(width)
        .border(2.0, ink)
        .fill(ink.alpha(0.2))
        .backdrop_blur(4.0)
        .child(mark)
        .accepts_payload(|_: &State, payload: &rune::DragPayload| payload.is::<sidebar::Moved>())
        .on_payload_hover(|s: &mut State, hover: &rune::PayloadHover, _: &mut Tx| {
            s.split_over = hover.phase() != rune::PayloadHoverPhase::Leave;
        })
        .on_payload_drop_as(
            |s: &mut State, moved: &sidebar::Moved, _: PointerEvent, tx: &mut Tx| {
                s.split_over = false;
                s.open_split(Pane::Channel(moved.0.clone()), tx);
            },
        );
    Some(if open {
        place.radius(8.0).pin(None, Some(0.0), Some(4.0), Some(4.0))
    } else {
        place.radius(4.0).pin(None, Some(4.0), Some(8.0), Some(4.0))
    })
}

/// Adds what lies over every part of the window.
fn over(s: &State, mut root: El, cx: &mut Cx<State>) -> El {
    root = root.children(huddle::invites(s));
    if s.plugins.draws(Hook::WindowOverlay) {
        root = root
            .children(s.plugins.window_overlay::<State>())
            .on_pointer_move(|s: &mut State, at| s.shared.pointer.set([at.x, at.y]));
    }
    root.children(messages::hint(s))
        .children(overlay::view(s, cx))
        .children(feedback::view(s, cx))
}

/// A conversation with its header, tabs and message box.
fn channel(s: &State, id: &Id, page: El, cx: &mut Cx<State>) -> El {
    conversation(s, id, page.child(header::view(s, id)), cx)
}

/// What is under the header of a channel.
fn conversation(s: &State, id: &Id, page: El, cx: &mut Cx<State>) -> El {
    if let Some(tab) = channel_tabs::page(s, id, cx) {
        return page.child(tab);
    }
    let page = page
        .child(messages::view(s, id, cx))
        .child(composer::view(s, id, None, cx));
    composer::drop_zone(s, page, id, None)
}

fn page_box(s: &State) -> El {
    col()
        .key("page")
        .role("main")
        .label(s.page_name())
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
}

pub fn page(s: &State, cx: &mut Cx<State>) -> El {
    let page = page_box(s);
    match &s.page {
        Page::Empty => match &s.link.error {
            Some(error) => page.center().child(
                ui::notice(
                    Icon::Offline,
                    "The workspace did not load",
                    &format!("{error}. Ruck tries again by itself."),
                )
                .child(
                    ui::button("retry", "Try now", Look::Plain)
                        .mt(12.0)
                        .on_press(|s: &mut State| s.reconnect()),
                ),
            ),
            None if s.in_window() => page,
            None => page.child(ui::loading("Loading the workspace")),
        },
        Page::Channel(id) => channel(s, id, page, cx),
        Page::Thread { channel, root } => {
            let thread = messages::thread::view(s, channel, *root, cx);
            page.child(composer::drop_zone(s, thread, channel, Some(*root)))
        }
        Page::Canvas(id) => page.children(canvas::page(s, id, cx)),
        Page::List(id) => page.children(lists::page(s, id, cx)),
        Page::Threads => page
            .child(ui::page_header("Threads"))
            .child(messages::thread::all(s, cx)),
        Page::Search => page.child(search::view(s, cx)),
        Page::Browse => page.child(directory::view(s, cx)),
        Page::Compose => compose::view(s, page, cx),
        Page::Drafts => page.child(drafts::view(s, cx)),
        Page::Files => page.child(files::view(s, cx)),
        Page::Workflows => page.child(workflows::view(s, cx)),
        Page::Workflow(_) => page.child(builder::view(s, cx)),
        Page::Runs(_) => page.child(builder::runs_view(s)),
        Page::Apps => page.child(workflows::apps_view(s)),
        Page::Unreads => page.child(unreads::view(s, cx)),
        Page::Huddles => page.child(huddles_page::view(s, cx)),
        Page::Saved => page.child(later::saved_page(s)),
        Page::Blank => page.child(blank(s)),
    }
}

/// Starts one of the mock's workflows from a link in a message.
fn start_workflow(s: &mut State, id: &str, tx: &mut Tx) {
    s.open_channel(&"C0017HELP".into(), tx);
    let link = format!("https://slack.com/shortcuts/{id}/0123456789abcdef");
    let on = Some(("C0017HELP".into(), ruck_slack::Ts::default()));
    workflows::open_link(s, &link, on, tx);
}

/// The page beside a list from which nothing is picked yet.
fn blank(s: &State) -> El {
    let drawing = match s.tab {
        crate::state::Tab::Later => icons::Solid::Bookmark,
        crate::state::Tab::Activity => icons::Solid::At,
        _ => icons::Solid::Bubble,
    };
    col()
        .key("blank")
        .w_full()
        .grow(1.0)
        .center()
        .child(drawing.el())
}
