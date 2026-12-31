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
        SelectedIndex = 0, HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox contextQuery = new() { Header = "Filter by name, path or ID", IsEnabled = false };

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
        var status = Paragraph("Turn on inspection to see this source. Unselected contexts stay in memory.");
        var checkedLabel = Caption("");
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
        var actions = Buttons(use, copy);
        actions.Visibility = Visibility.Collapsed;
        list.SelectionChanged += (_, _) => actions.Visibility = ShowIf(Current() is not null);
        list.DoubleTapped += async (_, _) => await GuardAsync(Choose);
        list.PreviewKeyDown += async (_, args) =>
        {
            if (args.Key != VirtualKey.Enter) return;
            args.Handled = true;
            await GuardAsync(Choose);
        };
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
            actions.Visibility = Visibility.Collapsed;
            if (explanation is not null || source is null)
            {
                status.Text = explanation ?? "";
                return;
            }
            int total = 0;
            foreach (var item in choices.EnumerateArray())
            {
                string name = Read(item, "name"), identity = Read(item, "key");
                if (!$"{name} {identity}".Contains(contextQuery.Text.Trim(), StringComparison.CurrentCultureIgnoreCase)) continue;
                if (++total > 200) continue;
                var panel = Stack(Label(name), Caption(identity));
                panel.Spacing = 3;
                var row = new ListViewItem { Content = panel, HorizontalContentAlignment = HorizontalAlignment.Stretch };
                ToolTipService.SetToolTip(row, $"{name}\n{identity}");
                ContextMenu(row, () => ChoiceMenu(item, () => ComposeFromContext(source, item)));
                records.Add(item);
                list.Items.Add(row);
                if (selected == identity) row.IsSelected = true;
            }
            if (total > 0 && list.SelectedIndex < 0) list.SelectedIndex = 0;
            status.Text = total switch
            {
                0 when contextQuery.Text.Trim().Length > 0 => "No matching targets.",
                0 when source == "Backup drive" => "Connect a removable or USB disk with a drive letter and volume ID.",
                0 when source == "Markdown tasks" => "Open a local project folder in Explorer, or browse in Compose.",
                0 => "Nothing present right now.",
                > 200 => $"Showing 200 of {total}. Type to narrow the list.",
                _ => $"{total} available. Pick a context to draft a reminder for its next arrival."
            };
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
        return WithStatus(Above(Stack(Split(contextKind, inspectNow, 1.5), contextQuery, checkedLabel, status, actions), list));
    }
}
