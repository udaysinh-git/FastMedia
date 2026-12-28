# Layout, sort, filter, selection
cmd-browse-move = Move in the grid
cmd-browse-open = Open
cmd-browse-parent = Parent folder
cmd-browse-back = Back
cmd-browse-forward = Forward
cmd-browse-toggle-selection = Add to or remove from the selection
cmd-browse-select-all = Select all
cmd-browse-select-none = Select none
cmd-browse-larger = Larger thumbnails
cmd-browse-smaller = Smaller thumbnails
cmd-browse-hidden-files = Hidden files
cmd-browse-sort = Sort
cmd-browse-descending = Reverse order
cmd-browse-reload = Reload folder
cmd-browse-sidebar = Places

# Header
browse-sort-name = Name
browse-sort-modified = Date
browse-sort-size = Size
browse-sort-kind = Type
browse-open-menu = Open
browse-view-menu = Sort and view
browse-more-folders = Folders above

# Status bar
browse-items =
    { $count ->
        [one] { $count } item
       *[other] { $count } items
    }
browse-selected = { $count } selected
browse-selected-size = { $count } selected, { $size }

# In place of the grid
browse-no-folder = Open a folder to begin
browse-not-opened = { $name } does not open

# Settings, by the keys of `browser` in settings.toml
settings-browser-folder-thumbnails = Folder thumbnails
settings-browser-folder-thumbnails-description = What the cell of a folder shows
settings-browser-folder-thumbnails-off = Folder icon
settings-browser-folder-thumbnails-cover = Cover picture only
settings-browser-folder-thumbnails-composed = Cover or first pictures
settings-browser-folder-thumbnails-remote = Folder thumbnails on servers
settings-browser-folder-thumbnails-remote-description = Looks into each folder on screen, which takes a few requests
