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
cmd-browse-cell = Square, cropped thumbnails
cmd-browse-hidden-files = Hidden files
cmd-browse-sort = Sort
cmd-browse-descending = Reverse order
cmd-browse-reload = Reload folder
cmd-browse-sidebar = Places
cmd-browse-folders-first = Folders first
cmd-browse-size = Thumbnail size
cmd-browse-look = Look at a file over the grid
cmd-browse-dismiss = Close, clear the filter or the selection
cmd-browse-filter = Filter
cmd-browse-filter-kind = Show only one kind
cmd-browse-subfolders = Include subfolders
cmd-browse-accept-new = Show new items
cmd-browse-grid = Grid
cmd-browse-list = List
cmd-browse-preview = Preview pane
cmd-browse-search = Search in all folders below
cmd-browse-group = Group by
cmd-browse-properties = Properties
cmd-browse-edit-path = Type a path
cmd-browse-next-folder = Next folder
cmd-browse-previous-folder = Previous folder
cmd-browse-open-in-window = Open folder in a new window
cmd-browse-invert-selection = Invert selection
cmd-browse-select-kind = Select all of this type
cmd-browse-select-pattern = Select by name

# Header
browse-sort-name = Name
browse-sort-modified = Date
browse-sort-size = Size
browse-sort-kind = Type
browse-sort-dimensions = Dimensions
browse-cell-size = Thumbnail size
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
browse-drive-removed = This drive was removed
browse-go-to-folder = Go to { $name }

# Settings, by the keys of `browser` in settings.toml
settings-browser-folder-thumbnails = Folder thumbnails
settings-browser-folder-thumbnails-description = What the cell of a folder shows
settings-browser-folder-thumbnails-off = Folder icon
settings-browser-folder-thumbnails-cover = Cover picture only
settings-browser-folder-thumbnails-composed = Cover or first pictures
settings-browser-folder-thumbnails-remote = Folder thumbnails on servers
settings-browser-folder-thumbnails-remote-description = Looks into each folder on screen, which takes a few requests
