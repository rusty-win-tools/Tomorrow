using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private Microsoft.UI.Dispatching.DispatcherQueueTimer? watch;
    private readonly SemaphoreSlim reminderGate = new(1, 1);
    private readonly List<InfoBar> watchWarnings = [];
    private readonly List<(TextBlock Totals, TextBlock Activity)> watchSummaries = [];
    private readonly List<Button> reviewAlerts = [];
    private static readonly string[] Kinds = ["Device", "Folder", "Network", "Backup drive", "Markdown tasks"];
    private JsonElement snapshot, editing, selectedTarget;
    private bool changing, dirty, submitting, restoringTarget;
    private string? allowedFolder;
    private Action<JsonElement>? showBook, showAlerts;
    private Action<ulong>? selectSaved;
    private Action? showLive;
    private readonly TextBox findAlert = new() { PlaceholderText = "Search active alerts" };
    private readonly ComboBox triggerType = new() { Header = "When", MinWidth = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox message = new() { Header = "Remind me to", AcceptsReturn = true,
        TextWrapping = TextWrapping.Wrap, MinHeight = 92, MaxHeight = 162, MaxLength = 500, PlaceholderText = "What should you remember?" };
    private readonly TextBox target = new();
    private readonly TextBlock guidance = Hint("");
    private readonly TextBlock binding = Hint("");
    private readonly TextBlock draftTitle = Heading("New reminder");
    private readonly CheckBox allow = new() { Content = Paragraph("Allow read-only Markdown scans in this folder") };
    private readonly NumberBox days = new() { Header = "Review every · days", Minimum = 1, Maximum = 365,
        Value = 30, SpinButtonPlacementMode = NumberBoxSpinButtonPlacementMode.Inline };
    private readonly ToggleSwitch inspect = new() { Header = "Live Windows contexts", OffContent = "Off", OnContent = "Watching" };
    private readonly TextBox findTarget = new() { PlaceholderText = "Find a name, path or ID" };
    private readonly ListView liveList = new();
    private readonly List<JsonElement> liveTargets = [];
    private readonly TextBlock liveStatus = Hint("");
    private readonly TextBlock liveChecked = RustyUi.Cell("", numeric: true, muted: true);
    private readonly Button browse = new() { Content = "Browse…" };
    private readonly ContentControl composer = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch
    };
    private string liveKey = "";
    private string Kind => (triggerType.SelectedItem as ComboBoxItem)?.Content as string ?? "Folder";
    private string? Inspecting => hostIndex switch
    {
        2 when inspect.IsOn => Kind,
        3 when inspectNow.IsOn => contextKind.SelectedItem as string,
        _ => null
    };

    private static StackPanel Stack(params UIElement[] items)
    {
        var panel = new StackPanel { Spacing = 10 };
        foreach (var item in items) panel.Children.Add(item);
        return panel;
    }

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static Grid Beside(FrameworkElement content, FrameworkElement action)
    {
        var layout = RustyUi.Cells((content, 1), (action, 1));
        layout.ColumnDefinitions[1].Width = GridLength.Auto;
        return layout;
    }

    private static Grid Inspector(FrameworkElement list, FrameworkElement details, double weight)
    {
        const double breakpoint = 670;
        var layout = RustyUi.Pair(list, details, breakpoint, weight);
        // Both panes scroll independently, including when stacked in a short window.
        layout.RowDefinitions[0].Height = new GridLength(1, GridUnitType.Star);
        layout.SizeChanged += (_, args) => layout.RowDefinitions[1].Height = args.NewSize.Width < breakpoint
            ? new GridLength(1.3, GridUnitType.Star) : GridLength.Auto;
        return layout;
    }

    private static Grid Above(FrameworkElement top, FrameworkElement body)
    {
        var layout = new Grid { RowSpacing = 12 };
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new RowDefinition());
        Grid.SetRow(body, 1);
        layout.Children.Add(top);
        layout.Children.Add(body);
        return layout;
    }

    private static TextBlock Paragraph(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static string Read(JsonElement data, string key) => data.GetProperty(key).GetString() ?? "";
    private static bool Has(JsonElement data) => data.ValueKind == JsonValueKind.Object;
    private static bool Test(JsonElement data, string key) => data.GetProperty(key).GetBoolean();
    private static bool Folder(string kind) => kind is "Folder" or "Markdown tasks";
    private static bool Review(string kind) => kind is "Backup drive" or "Markdown tasks";
    private static string Suggest(string kind) => kind switch
    {
        "Backup drive" => "Check that the latest backup can be restored",
        "Markdown tasks" => "Review unfinished Markdown tasks",
        _ => ""
    };

    private Task ReviewAlerts()
    {
        findAlert.Text = "";
        GoTo(1);
        return Task.CompletedTask;
    }

    private Grid WithStatus(FrameworkElement body, bool alerts = false)
    {
        var bar = new InfoBar { Severity = InfoBarSeverity.Warning, IsClosable = false };
        var summary = Hint("Loading reminders…");
        var activity = Hint("");
        activity.TextAlignment = TextAlignment.Right;
        summary.VerticalAlignment = activity.VerticalAlignment = VerticalAlignment.Center;
        watchWarnings.Add(bar);
        watchSummaries.Add((summary, activity));
        bar.ActionButton = ActionButton("Recheck", async () =>
        {
            if (Has(snapshot) && Read(snapshot, "warning").Length > 0) await SendAsync(new { op = "retry" });
            await RefreshAsync();
        });
        var review = ActionButton("Review alerts", ReviewAlerts);
        review.Visibility = Visibility.Collapsed;
        if (!alerts) reviewAlerts.Add(review);
        var status = RustyUi.Inset(Beside(RustyUi.Pair(summary, activity, 450), review));
        status.Padding = new(12, 7, 12, 7);
        var header = Stack(status, new ScrollViewer { Content = bar, MaxHeight = 124 });
        header.Spacing = 0;
        return Above(header, body);
    }

    private async Task SendAsync(object request)
    {
        await reminderGate.WaitAsync();
        try
        {
            if (hostClosing) return;
            bool first = !Has(snapshot);
            snapshot = await CallAsync(request);
            if (hostClosing) return;
            var rules = snapshot.GetProperty("rules");
            int alerts = rules.EnumerateArray().Count(rule => Read(rule, "state") == "alert");
            int armed = rules.EnumerateArray().Count(rule => Read(rule, "state") == "armed");
            int pending = rules.EnumerateArray().Count(rule => Test(rule, "scanning"));
            var checkedAt = DateTimeOffset.FromUnixTimeSeconds(snapshot.GetProperty("checked").GetInt64()).ToLocalTime();
            foreach (var (totals, activity) in watchSummaries)
            {
                int count = rules.GetArrayLength();
                totals.Text = $"{count} {(count == 1 ? "reminder" : "reminders")}  ·  {armed} armed  ·  {alerts} {(alerts == 1 ? "alert" : "alerts")}";
                activity.Text = $"Checked {checkedAt:T}  ·  " +
                    (pending == 0 ? "Minimize to keep watching" : $"Checking {pending} {(pending == 1 ? "project" : "projects")}…");
            }
            foreach (var button in reviewAlerts) button.Visibility = ShowIf(alerts > 0);
            retrySaves.Visibility = ShowIf(Read(snapshot, "warning").Length > 0);
            string error = string.Join("\n", new[] { Read(snapshot, "warning"), Read(snapshot, "errors") }.Where(x => x.Length > 0));
            foreach (var bar in watchWarnings)
            {
                bar.Message = error;
                bar.IsOpen = error.Length != 0;
            }
            showBook?.Invoke(rules);
            showAlerts?.Invoke(rules);
            if (snapshot.TryGetProperty("saved", out var saved) && saved.ValueKind == JsonValueKind.Number)
                selectSaved?.Invoke(saved.GetUInt64());
            UpdateLive();
            if (Test(snapshot, "alert") || (first && alerts > 0))
            {
                if (!dirty && !hostDialog && !hostCheckingClose) await ReviewAlerts();
                else Notify("A reminder is ready. Open Alerts to review it.");
            }
            if (watch is { IsRunning: false }) watch.Start();
        }
        finally { reminderGate.Release(); }
    }

    private Task PollAsync() => PollAsync(false);
    private Task RefreshAsync() => PollAsync(true);

    private async Task PollAsync(bool refresh)
    {
        if (hostClosing || hostCheckingClose || (!refresh && reminderGate.CurrentCount == 0)) return;
        try { await SendAsync(new { op = "poll", refresh, inspect = Inspecting, window = (long)Hwnd }); }
        catch (Exception error)
        {
            watch?.Stop();
            foreach (var (totals, activity) in watchSummaries)
            {
                totals.Text = "Monitoring paused";
                activity.Text = "Refresh to retry";
            }
            foreach (var bar in watchWarnings)
            {
                bar.Message = $"Monitoring paused: {error.Message} Check local data in Settings. Existing files will not be replaced.";
                bar.IsOpen = true;
            }
            throw;
        }
    }

    private async Task ApplyAsync(JsonElement row, string action, int minutes = 0)
    {
        if (submitting || hostClosing) return;
        ulong id = row.GetProperty("id").GetUInt64();
        bool thisDraft = Has(editing) && editing.GetProperty("id").GetUInt64() == id;
        bool confirmed = action switch
        {
            "verify" => await ConfirmAsync("Record a backup verification?",
                $"Confirm you personally checked the backup and tested recovery.\n\n{Read(row, "current")}\nVolume {Read(row, "target")}\n\nTomorrow only records the date; it does not inspect the backup.", "Mark verified"),
            "delete" => await ConfirmAsync("Delete this reminder?",
                $"{Read(row, "message")}\n\nIts alert, review history{(thisDraft && dirty ? ", unsaved edits" : "")} and monitoring rule will be removed.", "Delete"),
            _ => true
        };
        if (!confirmed) return;
        await SendAsync(new { op = "apply", id, stamp = row.GetProperty("action_stamp"), action, minutes, confirmed });
        if (thisDraft && action == "delete") ResetDraft(default);
        Notify(action switch
        {
            "verify" => "Verification recorded and review rearmed.",
            "recheck" => "Rechecking tasks. Only a complete scan can clear an existing alert.",
            "snooze" => $"Snoozed for {minutes} minutes.",
            "dismiss" => "Dismissed. Rearm this reminder to resume watching.",
            "rearm" => "Rearmed. Waiting for the next arrival.",
            _ => "Reminder deleted."
        }, InfoBarSeverity.Success);
    }

    private Task CopyText(string text, string success)
    {
        var data = new DataPackage();
        data.SetText(text);
        if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
            throw new InvalidOperationException("The clipboard is busy. Try again.");
        Notify(success, InfoBarSeverity.Success);
        return Task.CompletedTask;
    }

    private Border TaskCard(JsonElement rule, JsonElement task)
    {
        string location = $"{Read(task, "path")}:{task.GetProperty("line")}";
        var copy = ActionButton("Copy location", () => CopyText(location, "Copied the path and line."));
        var open = ActionButton("Open note…", async () =>
        {
            if (await ConfirmAsync("Open this note in Notepad?", $"{location}\n\nCheck the line in your editor. Tomorrow never edits your notes.", "Open"))
                await SendAsync(new { op = "source", id = rule.GetProperty("id"), stamp = rule.GetProperty("action_stamp"), task, confirmed = true });
        });
        AutomationProperties.SetName(open, $"Open note: {location}");
        AutomationProperties.SetName(copy, $"Copy location: {location}");
        var taskRow = Stack(Paragraph($"☐  {Read(task, "text")}"),
            RustyUi.Cells((Hint(Read(task, "file")), 2.8),
                (RustyUi.Cell($"Line {task.GetProperty("line")}", numeric: true, muted: true), 1)),
            RustyUi.Toolbar(open, copy));
        taskRow.Spacing = 6;
        return RustyUi.Inset(taskRow);
    }

    private StackPanel Details(JsonElement rule)
    {
        var state = Read(rule, "state");
        var title = Heading(Read(rule, "message"));
        title.TextWrapping = TextWrapping.Wrap;
        title.TextTrimming = TextTrimming.None;
        var name = Paragraph(Read(rule, "name"));
        name.IsTextSelectionEnabled = true;
        var details = Stack(Beside(Paragraph(Read(rule, "status")), RustyUi.Badge(Read(rule, "kind"))), title);
        if (state == "alert")
            details.Children.Add(RustyUi.Toolbar(ActionButton("Snooze 10 min", () => ApplyAsync(rule, "snooze", 10)),
                ActionButton("Snooze 1 hr", () => ApplyAsync(rule, "snooze", 60))));
        var context = Stack(Hint(Read(rule, "condition")), name, Hint(Read(rule, "current")));
        context.Spacing = 6;
        if (rule.GetProperty("selected") is { ValueKind: JsonValueKind.Object } selected)
        {
            string key = Read(selected, "key");
            if (key != name.Text)
            {
                var identity = Hint(key);
                identity.IsTextSelectionEnabled = true;
                context.Children.Add(identity);
            }
            context.Children.Add(ActionButton("Copy identity", () => CopyText(key, "Copied the identity.")));
        }
        details.Children.Add(RustyUi.Inset(context));
        if (Read(rule, "event") is { Length: > 0 } last)
            details.Children.Add(RustyUi.Cells((Hint("Last arrival"), 1), (RustyUi.Cell(last, numeric: true), 1.45)));
        if (Read(rule, "detail") is { Length: > 0 } detail) details.Children.Add(Paragraph(detail));
        if (Read(rule, "kind") == "Backup drive")
            details.Children.Add(Hint("Review your backup and test recovery yourself. Tomorrow checks only the volume identity."));
        if (Test(rule, "can_verify"))
            details.Children.Add(ActionButton("Mark verified…", () => ApplyAsync(rule, "verify"), true));
        else if (Read(rule, "kind") == "Backup drive" && state != "dismissed")
            details.Children.Add(Paragraph("Reconnect this volume to record a manual verification."));
        if (Test(rule, "can_recheck"))
        {
            details.Children.Add(Paragraph("Recheck after editing. A complete scan with no unfinished tasks clears the alert."));
            details.Children.Add(ActionButton("Recheck tasks", () => ApplyAsync(rule, "recheck"), true));
        }
        if (state == "alert")
            details.Children.Add(Hint("Rearm waits for the next arrival. Dismiss pauses the rule."));
        var actions = RustyUi.Toolbar();
        if (state != "armed") actions.Children.Add(ActionButton("Rearm", () => ApplyAsync(rule, "rearm")));
        if (state != "dismissed") actions.Children.Add(ActionButton("Dismiss", () => ApplyAsync(rule, "dismiss")));
        actions.Children.Add(ActionButton("Edit", () => OpenDraftAsync(rule)));
        actions.Children.Add(ActionButton("Delete…", () => ApplyAsync(rule, "delete")));
        details.Children.Add(actions);
        var content = Stack(Card(details));
        var tasks = rule.GetProperty("tasks").EnumerateArray().ToArray();
        foreach (var task in tasks.Take(5)) content.Children.Add(TaskCard(rule, task));
        if (tasks.Length > 5)
        {
            var more = new Expander { Header = $"Show {tasks.Length - 5} more tasks", HorizontalAlignment = HorizontalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Stretch };
            more.Expanding += (_, _) => more.Content ??= Stack(tasks.Skip(5).Select(task => TaskCard(rule, task)).ToArray());
            content.Children.Add(more);
        }
        return content;
    }

    private MenuFlyout RuleMenu(JsonElement rule)
    {
        var menu = new MenuFlyout();
        void Add(string label, Func<Task> action)
        {
            var item = new MenuFlyoutItem { Text = label };
            item.Click += async (_, _) => await GuardAsync(action);
            menu.Items.Add(item);
        }
        string state = Read(rule, "state");
        Add("Edit", () => OpenDraftAsync(rule));
        if (state == "alert")
        {
            Add("Snooze 10 min", () => ApplyAsync(rule, "snooze", 10));
            Add("Snooze 1 hr", () => ApplyAsync(rule, "snooze", 60));
        }
        if (Test(rule, "can_verify")) Add("Mark verified…", () => ApplyAsync(rule, "verify"));
        if (Test(rule, "can_recheck")) Add("Recheck tasks", () => ApplyAsync(rule, "recheck"));
        if (state != "armed") Add("Rearm", () => ApplyAsync(rule, "rearm"));
        if (state != "dismissed") Add("Dismiss", () => ApplyAsync(rule, "dismiss"));
        menu.Items.Add(new MenuFlyoutSeparator());
        Add("Delete…", () => ApplyAsync(rule, "delete"));
        return menu;
    }

    private static void ContextMenu(ListViewItem row, Func<MenuFlyout> create)
    {
        row.ContextRequested += (_, args) =>
        {
            row.IsSelected = true;
            var menu = create();
            if (args.TryGetPosition(row, out var point))
                menu.ShowAt(row, new FlyoutShowOptions { Position = point });
            else menu.ShowAt(row);
            args.Handled = true;
        };
    }

    private static string TriggerHint(string kind) => kind switch
    {
        "Device" => "When a specific device connects.",
        "Network" => "When Windows joins a network profile.",
        "Backup drive" => "When a drive returns and a manual review is due.",
        "Markdown tasks" => "When a project reopens with unfinished tasks.",
        _ => "When a folder opens in File Explorer."
    };

    private Grid ReminderChoices()
    {
        return RustyUi.Tiles(Kinds.Select(kind =>
        {
            var button = ActionButton(kind, () => OpenDraftAsync(default, kind));
            button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            button.VerticalAlignment = VerticalAlignment.Stretch;
            button.VerticalContentAlignment = VerticalAlignment.Top;
            button.Padding = new(14);
            button.Content = Stack(Heading(kind), Hint(TriggerHint(kind)));
            AutomationProperties.SetName(button, $"New {kind} reminder. {TriggerHint(kind)}");
            return button;
        }), 216, 3);
    }

    private Grid BookPage(bool alerts, TextBox search, out Action<JsonElement> render)
    {
        var list = new ListView();
        AutomationProperties.SetName(list, alerts ? "Active alerts" : "Saved reminders");
        var details = new ScrollViewer();
        var panes = Inspector(list, details, .83);
        var empty = new ScrollViewer { Visibility = Visibility.Collapsed };
        var body = new Grid { Children = { panes, empty } };
        var filter = new ComboBox { HorizontalAlignment = HorizontalAlignment.Stretch,
            ItemsSource = new[] { "All states", "Armed", "Alert", "Snoozed", "Dismissed" }, SelectedIndex = 0,
            MinWidth = 0, Visibility = ShowIf(!alerts) };
        AutomationProperties.SetName(filter, "Filter by state");
        string prior = "";
        string inspected = "";
        ulong? inspectedId = null;
        JsonElement rules = default;
        var visible = new List<JsonElement>();
        JsonElement? Current() => list.SelectedIndex >= 0 && list.SelectedIndex < visible.Count ? visible[list.SelectedIndex] : null;
        void Populate()
        {
            if (rules.ValueKind != JsonValueKind.Array) return;
            ulong? active = Current()?.GetProperty("id").GetUInt64();
            int next = 0;
            string query = search.Text.Trim();
            list.Items.Clear();
            visible.Clear();
            foreach (var rule in rules.EnumerateArray()
                .OrderByDescending(r => alerts && r.GetProperty("event_at").ValueKind == JsonValueKind.Number ? r.GetProperty("event_at").GetInt64() : 0)
                .ThenByDescending(r => r.GetProperty("id").GetUInt64()))
            {
                var state = Read(rule, "state");
                if (alerts && state != "alert" || !alerts && filter.SelectedIndex > 0 &&
                    !state.Equals(filter.SelectedItem?.ToString(), StringComparison.OrdinalIgnoreCase)) continue;
                string haystack = $"{Read(rule, "message")} {Read(rule, "name")} {Read(rule, "kind")} {Read(rule, "target")}";
                if (!haystack.Contains(query, StringComparison.OrdinalIgnoreCase)) continue;
                if (active == rule.GetProperty("id").GetUInt64()) next = list.Items.Count;
                var name = RustyUi.Cell(Read(rule, "message").ReplaceLineEndings(" "));
                name.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
                name.TextWrapping = TextWrapping.Wrap;
                name.MaxLines = 2;
                var status = RustyUi.Cell(Read(rule, "status"), muted: state != "alert");
                status.TextAlignment = TextAlignment.Right;
                var item = Stack(name, RustyUi.Cells((RustyUi.Cell(Read(rule, "kind"), muted: true), 1), (status, 1.74)));
                item.Spacing = 4;
                visible.Add(rule);
                var row = new ListViewItem { Content = item, Style = StyleFor("ResultItem") };
                ContextMenu(row, () => RuleMenu(rule));
                string description = $"{Read(rule, "message")}\n{Read(rule, "condition")} · {Read(rule, "name")}\n{status.Text}";
                AutomationProperties.SetName(row, description);
                ToolTipService.SetToolTip(row, description);
                list.Items.Add(row);
            }
            panes.Visibility = ShowIf(visible.Count > 0);
            empty.Visibility = ShowIf(visible.Count == 0);
            if (visible.Count > 0)
            {
                empty.Content = null;
                list.SelectedIndex = next;
            }
            else
            {
                inspected = "";
                inspectedId = null;
                details.Content = null;
                bool filtered = query.Length > 0 || filter.SelectedIndex > 0;
                var panel = Stack(RustyUi.Empty(alerts ? "\uEA8F" : "\uE8FD",
                    filtered ? "No matches" : alerts ? "No active alerts" : "Choose a trigger",
                    filtered ? "Try another search or clear the filter." : alerts ?
                        "New alerts appear here. Check Reminders for snoozed or dismissed items." :
                        "The first check sets a baseline. If the target is already present, it must leave and return."));
                if (filtered) panel.Children.Add(ActionButton("Clear filter", Clear));
                else if (alerts) panel.Children.Add(ActionButton("View reminders", () => { GoTo(0); return Task.CompletedTask; }));
                else panel.Children.Add(ReminderChoices());
                empty.Content = panel;
            }
        }
        list.SelectionChanged += (_, _) =>
        {
            if (Current() is JsonElement row)
            {
                string version = row.GetRawText();
                if (inspected == version) return;
                ulong id = row.GetProperty("id").GetUInt64();
                inspected = version;
                details.Content = Details(row);
                if (id != inspectedId) details.ChangeView(null, 0, null, true);
                inspectedId = id;
            }
        };
        list.DoubleTapped += async (_, _) =>
        {
            if (Current() is JsonElement row) await GuardAsync(() => OpenDraftAsync(row));
        };
        list.PreviewKeyDown += async (_, args) =>
        {
            if (Current() is not JsonElement row || args.Key is not (VirtualKey.Enter or VirtualKey.Delete)) return;
            args.Handled = true;
            await GuardAsync(() => args.Key == VirtualKey.Enter ? OpenDraftAsync(row) : ApplyAsync(row, "delete"));
        };
        Task Clear()
        {
            filter.SelectedIndex = 0;
            search.Text = "";
            return Task.CompletedTask;
        }
        if (!alerts) selectSaved = id =>
        {
            filter.SelectedIndex = 0;
            search.Text = "";
            Populate();
            int index = visible.FindIndex(rule => rule.GetProperty("id").GetUInt64() == id);
            if (index >= 0)
            {
                list.SelectedIndex = index;
                list.ScrollIntoView(list.SelectedItem);
            }
        };
        search.TextChanged += (_, _) => Populate();
        filter.SelectionChanged += (_, _) => Populate();
        render = value =>
        {
            string key = value.GetRawText();
            if (key == prior) return;
            prior = key;
            rules = value;
            Populate();
        };
        var clear = IconButton("\uE711", "Clear search and filter");
        clear.Click += async (_, _) => await Clear();
        var queryBox = Beside(search, clear);
        return WithStatus(Above(alerts ? queryBox : RustyUi.Pair(queryBox, filter, 450, 2.45), body), alerts);
    }

    private void SetTarget(string value, JsonElement selection, bool consent)
    {
        changing = true;
        target.Text = value;
        changing = false;
        selectedTarget = selection;
        if (!Has(selection)) liveList.SelectedIndex = -1;
        binding.Text = !Has(selection) ? "" : Kind switch
        {
            "Network" => $"Profile ID · {Read(selection, "key")}",
            "Device" => Read(selection, "name"),
            "Backup drive" => $"{Read(selection, "name")}\n{Read(selection, "key")}",
            _ => ""
        };
        binding.Visibility = ShowIf(binding.Text.Length > 0);
        allow.IsChecked = consent;
        allowedFolder = consent ? value : null;
    }

    private void ConfigureDraft()
    {
        bool backup = Kind == "Backup drive";
        target.Visibility = ShowIf(!backup);
        browse.Visibility = ShowIf(Folder(Kind));
        allow.Visibility = ShowIf(Kind == "Markdown tasks");
        days.Visibility = ShowIf(backup);
        (target.Header, guidance.Text) = Kind switch
        {
            "Device" => ("Device instance ID", "Choose a present device or paste the full Windows instance ID. A display name is not sufficient."),
            "Network" => ("Profile name", "Choose a live profile to bind its ID. Typing instead matches the exact name, not proof of trust."),
            "Backup drive" => ("Volume", "Turn on Live Windows contexts to choose a USB or removable volume. Review on its next return, then after the chosen interval. The volume ID follows drive-letter changes. No backup files are inspected."),
            "Markdown tasks" => ("Local project subfolder", "On return in Explorer, read up to 128 Markdown files in this folder and its subfolders. Hidden, linked and ignored entries are skipped. Task previews stay in memory."),
            _ => ("Absolute folder path", "Open this exact folder in File Explorer. Child folders and editor windows do not count. This rule never scans files.")
        };
        UpdateLive();
    }

    private void ResetDraft(JsonElement rule, string preferred = "Folder")
    {
        changing = true;
        editing = rule;
        bool edit = Has(rule);
        string kind = edit ? Read(rule, "kind") : preferred;
        draftTitle.Text = edit ? "Edit reminder" : "New reminder";
        foreach (ComboBoxItem option in triggerType.Items)
        {
            string label = (string)option.Content;
            option.IsEnabled = !edit || Review(label) == Review(kind);
            if (label == kind) triggerType.SelectedItem = option;
        }
        message.Text = edit ? Read(rule, "message") : Suggest(kind);
        days.Value = edit ? rule.GetProperty("days").GetInt32() : 30;
        findTarget.Text = "";
        inspect.IsOn = false;
        SetTarget(edit ? Read(rule, "target") : "", edit ? rule.GetProperty("selected") : default, edit && kind == "Markdown tasks");
        ConfigureDraft();
        dirty = false;
    }

    private async Task<bool> CanDiscardAsync() => !submitting && (!dirty || await ConfirmAsync(
        "Discard this draft?", "Unsaved reminder changes will be lost.", "Discard"));

    private async Task OpenDraftAsync(JsonElement rule, string preferred = "Folder")
    {
        if (!await CanDiscardAsync()) return;
        ResetDraft(rule, preferred);
        GoTo(2);
        message.Focus(FocusState.Programmatic);
    }

    private async Task<string> CheckFolderAsync(string[] paths)
    {
        var checkedPath = await CallAsync(new { op = "folder", paths });
        return Read(checkedPath, "path");
    }

    private async Task ReviewFoldersAsync(string[] paths)
    {
        if (submitting || hostClosing || hostDialog) return;
        string path = await CheckFolderAsync(paths);
        if (submitting || hostClosing || hostDialog) return;
        if ((dirty || Has(editing)) && Folder(Kind))
        {
            if (!await ConfirmAsync("Use this folder in your draft?",
                $"{path}\n\nKeep your reminder text and replace only its target. Any scan consent will be cleared.", "Use folder")) return;
        }
        else
        {
            if (!await CanDiscardAsync()) return;
            ResetDraft(default);
        }
        SetTarget(path, default, false);
        dirty = true;
        GoTo(2);
        message.Focus(FocusState.Programmatic);
    }

    private async Task SaveDraftAsync()
    {
        if (submitting || hostClosing) return;
        if (Kind == "Backup drive" && (!double.IsFinite(days.Value) || days.Value != Math.Truncate(days.Value)))
            throw new InvalidOperationException("Choose a whole number of days.");
        submitting = true;
        composer.IsEnabled = false;
        try
        {
            await SendAsync(new
            {
                op = "save", id = Has(editing) ? editing.GetProperty("id").GetUInt64() : (ulong?)null,
                stamp = Has(editing) ? editing.GetProperty("stamp") : (JsonElement?)null,
                kind = Kind, message = message.Text, target = target.Text,
                selected = Has(selectedTarget) ? selectedTarget : (JsonElement?)null,
                days = Kind == "Backup drive" ? (int)days.Value : 30, consent = allowedFolder
            });
            ResetDraft(default);
            GoTo(0);
            Notify("Reminder saved. Keep Tomorrow open to watch for changes.", InfoBarSeverity.Success);
        }
        finally { composer.IsEnabled = true; submitting = false; }
    }

    private string? SourceStatus(string? source, TextBlock checkedLabel)
    {
        checkedLabel.Visibility = Visibility.Collapsed;
        if (source is null) return "Turn on inspection to see this source. Only sources needed by saved rules are monitored otherwise.";
        if (!Has(snapshot) || Read(snapshot, "inspect") != source
            || snapshot.GetProperty("source_checked") is not { ValueKind: JsonValueKind.Number } checkedAt)
            return "Checking Windows…";
        var at = DateTimeOffset.FromUnixTimeSeconds(checkedAt.GetInt64()).ToLocalTime();
        checkedLabel.Text = $"Last check · {at:T}";
        checkedLabel.Visibility = Visibility.Visible;
        return Test(snapshot, "source_ready") ? null : "Unable to check this source. Press F5 to try again.";
    }

    private void UpdateLive()
    {
        showLive?.Invoke();
        var inspectKind = hostIndex == 2 ? Inspecting : null;
        var status = SourceStatus(inspectKind, liveChecked);
        findTarget.IsEnabled = inspectKind != null;
        findTarget.Visibility = ShowIf(inspectKind != null);
        if (status != null)
        {
            liveList.Items.Clear();
            liveTargets.Clear();
            liveList.Visibility = Visibility.Collapsed;
            liveKey = "";
            liveStatus.Text = status;
            return;
        }
        var choices = snapshot.GetProperty("choices");
        string key = $"{inspectKind}\n{findTarget.Text}\n{choices.GetRawText()}";
        if (key == liveKey) return;
        liveKey = key;
        liveList.Items.Clear();
        liveTargets.Clear();
        int matches = 0;
        foreach (var item in choices.EnumerateArray())
        {
            string name = Read(item, "name"), id = Read(item, "key");
            if (!$"{name} {id}".Contains(findTarget.Text.Trim(), StringComparison.OrdinalIgnoreCase)) continue;
            if (++matches > 80) continue;
            var row = ContextRow(item, () =>
            {
                SetTarget(Read(item, Kind == "Network" ? "name" : "key"), item, false);
                dirty = true;
                return Task.CompletedTask;
            });
            liveTargets.Add(item);
            liveList.Items.Add(row);
        }
        liveList.Visibility = ShowIf(matches > 0);
        if (Has(selectedTarget))
        {
            // A poll or search must not count as a new choice and clear scan permission.
            restoringTarget = true;
            try { liveList.SelectedIndex = liveTargets.FindIndex(item => Read(item, "key") == Read(selectedTarget, "key")); }
            finally { restoringTarget = false; }
        }
        liveStatus.Text = matches switch
        {
            0 => "No matching contexts. Connect or open the target and refresh.",
            > 80 => $"Showing 80 of {matches}. Type to narrow the list.",
            _ => $"{matches} available · Select a target to use it."
        };
    }

    private Grid Composer()
    {
        foreach (string title in Kinds)
            triggerType.Items.Add(new ComboBoxItem { Content = title });
        browse.VerticalAlignment = VerticalAlignment.Bottom;
        target.TextWrapping = TextWrapping.Wrap;
        target.MaxHeight = 112;
        binding.IsTextSelectionEnabled = true;
        AutomationProperties.SetName(allow, "Allow read-only Markdown scans in this folder");
        browse.Click += async (_, _) => await GuardAsync(async () =>
        {
            string originalKind = Kind;
            if (await OpenFolderAsync() is string input)
            {
                string path = await CheckFolderAsync([input]);
                if (submitting || hostClosing || Kind != originalKind) return;
                SetTarget(path, default, false);
                dirty = true;
            }
        });
        triggerType.SelectionChanged += async (_, args) =>
        {
            if (changing || args.AddedItems.Count == 0) return;
            var previous = args.RemovedItems.FirstOrDefault() is ComboBoxItem old ? (string)old.Content : "";
            if (string.IsNullOrWhiteSpace(message.Text) || message.Text == Suggest(previous)) message.Text = Suggest(Kind);
            SetTarget(Folder(Kind) && Folder(previous) ? target.Text : "", default, false);
            findTarget.Text = "";
            dirty = true;
            ConfigureDraft();
            if (inspect.IsOn) await GuardAsync(PollAsync);
        };
        message.TextChanging += (_, _) => { if (!changing) dirty = true; };
        days.ValueChanged += (_, _) => { if (!changing) dirty = true; };
        target.TextChanging += (_, _) =>
        {
            if (changing) return;
            selectedTarget = default;
            liveList.SelectedIndex = -1;
            binding.Visibility = Visibility.Collapsed;
            allow.IsChecked = false;
            allowedFolder = null;
            dirty = true;
        };
        allow.Click += (_, _) => { allowedFolder = allow.IsChecked == true ? target.Text : null; dirty = true; };
        inspect.Toggled += async (_, _) =>
        {
            if (changing) return;
            UpdateLive();
            await GuardAsync(PollAsync);
        };
        AutomationProperties.SetName(findTarget, "Find a live target");
        AutomationProperties.SetName(liveList, "Available Windows contexts");
        findTarget.TextChanged += (_, _) => UpdateLive();
        liveList.SelectionChanged += (_, _) =>
        {
            if (restoringTarget || liveList.SelectedIndex < 0 || liveList.SelectedIndex >= liveTargets.Count) return;
            var choice = liveTargets[liveList.SelectedIndex];
            SetTarget(Read(choice, Kind == "Network" ? "name" : "key"), choice, false);
            dirty = true;
        };
        var form = Card(Stack(RustyUi.Pair(draftTitle, triggerType, 348, .9), message, Beside(target, browse),
            binding, guidance, days, allow,
            Hint("Changing the target rearms this reminder. The first successful check is a baseline."),
            RustyUi.Toolbar(ActionButton("Save reminder", SaveDraftAsync, true), ActionButton("Discard", async () =>
            {
                if (!await CanDiscardAsync()) return;
                ResetDraft(default);
                GoTo(0);
            }))));
        var contexts = Card(Stack(inspect, findTarget, liveStatus, liveChecked, liveList));
        form.VerticalAlignment = contexts.VerticalAlignment = VerticalAlignment.Top;
        var page = new ScrollViewer { Content = RustyUi.Pair(form, contexts, 714, 1.24) };
        liveList.MaxHeight = 336;
        page.SizeChanged += (_, args) => liveList.MaxHeight = Math.Max(184, args.NewSize.Height - 224);
        return WithStatus(page);
    }

    private void BuildPages()
    {
        ReceivePathsAsync = ReviewFoldersAsync;
        var find = new TextBox { PlaceholderText = "Search reminders" };
        AutomationProperties.SetName(find, "Search reminders");
        AutomationProperties.SetName(findAlert, "Search active alerts");
        var book = BookPage(false, find, out showBook);
        var alerts = BookPage(true, findAlert, out showAlerts);
        composer.Content = Composer();
        Panel Tools() => RustyUi.Toolbar(ActionButton("Refresh", RefreshAsync), ActionButton("New reminder", () => OpenDraftAsync(default), true));
        AddPage("Reminders", "\uE8FD", book, PollAsync, Tools());
        AddPage("Alerts", "\uEA8F", alerts, PollAsync, Tools());
        AddPage("Compose", "\uE70F", composer, PollAsync, ActionButton("Refresh", RefreshAsync));
        AddPage("Live now", "\uE9D9", LivePage(), PollAsync, ActionButton("Refresh", RefreshAsync));
        AddPage("Settings", "\uE713", SettingsPage(), CheckSettingsAsync, ActionButton("Recheck", CheckSettingsAsync));
        ResetDraft(default);
        watch = DispatcherQueue.CreateTimer();
        watch.Interval = TimeSpan.FromSeconds(1);
        watch.Tick += async (_, _) => await GuardAsync(PollAsync);
        AddAccelerator(VirtualKey.N, VirtualKeyModifiers.Control, async () => await GuardAsync(() => OpenDraftAsync(default)));
        AddAccelerator(VirtualKey.Enter, VirtualKeyModifiers.Control, async () =>
        {
            if (composer.Visibility == Visibility.Visible) await GuardAsync(SaveDraftAsync);
        });
        AddAccelerator(VirtualKey.F5, VirtualKeyModifiers.None, async () =>
            await GuardAsync(hostIndex == 4 ? CheckSettingsAsync : RefreshAsync));
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (composer.Visibility == Visibility.Visible)
            {
                if (inspect.IsOn) findTarget.Focus(FocusState.Keyboard);
                else inspect.Focus(FocusState.Keyboard);
            }
            else if (hostIndex == 3)
            {
                if (inspectNow.IsOn) contextQuery.Focus(FocusState.Keyboard);
                else inspectNow.Focus(FocusState.Keyboard);
            }
            else
            {
                if (hostIndex == 4) GoTo(0);
                (alerts.Visibility == Visibility.Visible ? findAlert : find).Focus(FocusState.Keyboard);
            }
        });
        Root.AllowDrop = true;
        Root.DragOver += (_, args) =>
        {
            if (!hostDialog && !submitting && args.DataView.Contains(StandardDataFormats.StorageItems))
                args.AcceptedOperation = DataPackageOperation.Copy;
        };
        Root.Drop += async (_, args) =>
        {
            if (hostDialog || submitting || !args.DataView.Contains(StandardDataFormats.StorageItems)) return;
            var pending = args.GetDeferral();
            await GuardAsync(async () =>
            {
                string path;
                try
                {
                    var items = await args.DataView.GetStorageItemsAsync();
                    if (items.Count != 1 || items[0] is not StorageFolder folder || string.IsNullOrEmpty(folder.Path))
                        throw new InvalidOperationException("Drop one folder to start a reminder.");
                    path = folder.Path;
                }
                finally { pending.Complete(); }
                await ReviewFoldersAsync([path]);
            });
        };
        CanClosePreviewAsync = async () =>
        {
            if (submitting || settingSignIn) return false;
            await reminderGate.WaitAsync();
            reminderGate.Release();
            bool pending = Has(snapshot) && Read(snapshot, "warning").Length > 0;
            return !dirty && !pending || await ConfirmAsync("Discard unsaved changes?",
                $"{(pending ? "Updated alerts have not been saved. " : "")}{(dirty ? "Your draft will be lost. " : "")}Closing stops monitoring.", "Discard");
        };
    }

    partial void OnPreviewClosed() => watch?.Stop();
}
