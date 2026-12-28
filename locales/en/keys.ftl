# The list of keys on the settings page
keys-title = Keys of all commands
keys-reset-all = Reset all keys
keys-were-reset =
    { $count ->
        [one] { $count } key is back to the default
       *[other] { $count } keys are back to the default
    }
keys-search = Command or key
keys-press = Press a key
keys-press-now = Press it now
keys-pressed = Key: { $key }
keys-show = Show
keys-all = All
keys-own = My changes
keys-conflicts = Conflicts
keys-without = Without a key
keys-nothing = No command matches
keys-no-conflicts = No key has two commands
keys-add = Add a key for { $name }
keys-reset = Back to the default keys of { $name }
keys-removed = { $key } was removed from { $name }
keys-needed = { $name } has no key now. You can still open it from the menu.
# A line of keys.toml that does nothing. $command is a name such as "nav.next"
keys-lost-command = { $key }: there is no command { $command }
# $context is a section of keys.toml, such as "viewer"
keys-lost-line = { $key } in [{ $context }]: this key or section does not exist
keys-lost-remove = Remove line

# The dialog that waits for a key
keys-ask = Key for "{ $name }" ({ $context })
keys-box = New key
keys-help = Press keys. Click or turn the wheel inside the box for a mouse key.
keys-no-key = No key has arrived. The system may keep this key for itself.
keys-taken = { $key } already does "{ $name }" ({ $context }).
keys-over = "{ $name }" ({ $context }) has this key too and wins there.
keys-under = "{ $name }" ({ $context }) has this key too. The new command wins over it.
keys-fixed = The grid needs this one, so it cannot be changed in the browser.
keys-careful = This changes something that you use often. "Reset all keys" brings it back.
keys-by-place = This place on any keyboard layout
keys-others = Other keys
keys-left-click = Left click
keys-set = Set key
keys-replace = Replace
keys-both = Do both
keys-keep-both = Keep both

# Where a key works
context-tool = Open tool
context-slideshow = Slideshow
context-look = Quick look with Space
context-compare = Compare
context-model = 3D models
context-panorama = Panoramas
context-playback = Video and audio
context-document = Documents
context-image = Pictures
context-viewer = Any file
context-browser = Browser
context-everywhere = Everywhere
