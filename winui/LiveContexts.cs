using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly ToggleSwitch inspectNow = new() { Header = "Inspect selected source", OffContent = "Off", OnContent = "On" };
    private readonly ComboBox contextKind = new() { Header = "Windows context", ItemsSource = Kinds,
        SelectedIndex = 0, MinWidth = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox contextQuery = new() { Header = "Filter by name, path or ID", IsEnabled = false };

    private ListViewItem ContextRow(JsonElement choice, Func<Task> use)
    {
        string name = Read(choice, "name"), key = Read(choice, "key");
        var label = RustyUi.Cell(name);
        label.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        var panel = Stack(label);
        panel.Spacing = 3;
        if (key != name) panel.Children.Add(RustyUi.Cell(key, muted: true));
        var row = new ListViewItem { Content = panel, Style = StyleFor("ResultItem") };
        string description = key == name ? name : $"{name}\n{key}";
        ToolTipService.SetToolTip(row, description);
        AutomationProperties.SetName(row, description);
        ContextMenu(row, () => ChoiceMenu(choice, use));
        return row;
    }

    private MenuFlyout ChoiceMenu(JsonElement choice, Func<Task> use)
    {
        var menu = new MenuFlyout();
        var choose = new MenuFlyoutItem { Text = "Use for reminder" };
        choose.Click += async (_, _) => await GuardAsync(use);
        menu.Items.Add(choose);
        var copy = new MenuFlyoutItem { Text = "Copy identity" };
        copy.Click += async (_, _) => await GuardAsync(() => CopyText(Read(choice, "key"), "Copied the identity."));
        menu.Items.Add(copy);
        return menu;
    }

    private async Task ComposeFromContext(string kind, JsonElement choice)
    {
        if (!await CanDiscardAsync()) return;
        ResetDraft(default, kind);
        SetTarget(Read(choice, kind == "Network" ? "name" : "key"), choice, false);
        dirty = true;
        inspectNow.IsOn = false;
        GoTo(2);
        message.Focus(FocusState.Programmatic);
    }

    private Grid LivePage()
    {
        var status = Hint("");
        var checkedLabel = RustyUi.Cell("", numeric: true, muted: true);
        var name = Heading("");
        name.TextWrapping = TextWrapping.Wrap;
        name.TextTrimming = TextTrimming.None;
        name.IsTextSelectionEnabled = true;
        var identityText = Paragraph("");
        identityText.IsTextSelectionEnabled = true;
        var trigger = Hint("");
        var list = new ListView();
        AutomationProperties.SetName(list, "Live Windows contexts");
        var records = new List<JsonElement>();
        string previous = "";
        JsonElement? Current() => list.SelectedIndex >= 0 && list.SelectedIndex < records.Count ? records[list.SelectedIndex] : null;
        Task Choose() => Current() is { } item && Inspecting is { } kind
            ? ComposeFromContext(kind, item) : Task.CompletedTask;
        var use = ActionButton("Use for reminder", Choose, true);
        var copy = ActionButton("Copy identity", () => Current() is { } item
            ? CopyText(Read(item, "key"), "Copied the identity.") : Task.CompletedTask);
        var detail = Card(Stack(name, trigger, RustyUi.Toolbar(use, copy), identityText));
        var viewer = new ScrollViewer { Content = detail };
        var panes = Inspector(list, viewer, 1.24);
        panes.Visibility = Visibility.Collapsed;
        var empty = new ScrollViewer();
        var body = new Grid { Children = { panes, empty } };
        list.SelectionChanged += (_, _) =>
        {
            detail.Visibility = ShowIf(Current() is not null);
            if (Current() is not { } item || Inspecting is not { } source) return;
            name.Text = Read(item, "name");
            trigger.Text = TriggerHint(source);
            identityText.Text = Read(item, "key");
            identityText.Visibility = ShowIf(identityText.Text != name.Text);
            viewer.ChangeView(null, 0, null, true);
        };
        list.DoubleTapped += async (_, _) => await GuardAsync(Choose);
        list.PreviewKeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter) return;
            args.Handled = true;
            await GuardAsync(Choose);
        };
        void ShowEmpty(string title, string description, bool filtered = false)
        {
            panes.Visibility = status.Visibility = Visibility.Collapsed;
            var panel = Stack(RustyUi.Empty("\uE9D9", title, description));
            if (filtered) panel.Children.Add(ActionButton("Clear filter", () =>
            {
                contextQuery.Text = "";
                contextQuery.Focus(FocusState.Keyboard);
                return Task.CompletedTask;
            }));
            empty.Content = panel;
            empty.Visibility = Visibility.Visible;
        }
        void Refresh()
        {
            string? source = hostIndex == 3 ? Inspecting : null;
            contextQuery.IsEnabled = source is not null;
            var explanation = SourceStatus(source, checkedLabel);
            var choices = explanation is null ? snapshot.GetProperty("choices") : default;
            string token = $"{source}\n{contextQuery.Text}\n{explanation ?? choices.GetRawText()}";
            if (token == previous) return;
            previous = token;
            string? selected = Current() is { } current ? Read(current, "key") : null;
            list.Items.Clear();
            records.Clear();
            if (explanation is not null || source is null)
            {
                ShowEmpty(source is null ? "Inspection is off" : $"{source} inspection", explanation ?? "");
                return;
            }
            int total = 0;
            foreach (var item in choices.EnumerateArray())
            {
                string name = Read(item, "name"), identity = Read(item, "key");
                if (!$"{name} {identity}".Contains(contextQuery.Text.Trim(), StringComparison.CurrentCultureIgnoreCase)) continue;
                if (++total > 200) continue;
                var row = ContextRow(item, () => ComposeFromContext(source, item));
                records.Add(item);
                list.Items.Add(row);
                if (selected == identity) row.IsSelected = true;
            }
            if (total == 0)
            {
                bool filtered = contextQuery.Text.Trim().Length > 0;
                ShowEmpty(filtered ? "No matching targets" : "Nothing present right now",
                    filtered ? "Try another name, path or ID." : source switch
                    {
                        "Backup drive" => "Connect a removable or USB disk with a drive letter and volume ID.",
                        "Markdown tasks" => "Open a local project folder in Explorer, or browse in Compose.",
                        "Folder" => "Open the folder in File Explorer, or browse in Compose.",
                        "Network" => "Join the network you want to use for this reminder.",
                        _ => "Connect the device, then refresh."
                    }, filtered);
                return;
            }
            panes.Visibility = status.Visibility = Visibility.Visible;
            empty.Visibility = Visibility.Collapsed;
            empty.Content = null;
            if (list.SelectedIndex < 0) list.SelectedIndex = 0;
            status.Text = total > 200 ? $"Showing 200 of {total}. Filter to narrow the list." : $"{total} available";
        }
        showLive = Refresh;
        contextQuery.TextChanged += (_, _) => Refresh();
        contextKind.SelectionChanged += async (_, _) =>
        {
            contextQuery.Text = "";
            Refresh();
            if (inspectNow.IsOn) await GuardAsync(PollAsync);
        };
        inspectNow.Toggled += async (_, _) =>
        {
            Refresh();
            await GuardAsync(PollAsync);
        };
        var controls = RustyUi.Pair(Beside(contextKind, inspectNow), contextQuery, 596, 1.3);
        return WithStatus(Above(Stack(controls, Beside(status, checkedLabel)), body));
    }
}
