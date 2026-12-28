# Texts of the components in fm-ui, units of size and time
kit-dismiss = Dismiss
# The frame counter. "+" stands behind the total while the folder is still being listed.
kit-counter = { $position } / { $total }
kit-counter-listing = { $position } / { $total }+
kit-dimensions = { $width } x { $height }
# Between the whole and the decimal part of a number
kit-decimal-mark = .
kit-size-bytes =
    { $count ->
        [one] { $count } byte
       *[other] { $count } bytes
    }
kit-size-kb = { $size } kB
kit-size-mb = { $size } MB
kit-size-gb = { $size } GB
kit-size-tb = { $size } TB
# Panels at the edges, and the values of the info panel
kit-pin = Pin
kit-unpin = Unpin
kit-copied = Copied

# Controls of the settings page
# In place of the value while it is outside its range. Both have their unit: "1 s to 60 s"
kit-number-range = { $low } to { $high }
# For screen readers: the value of a slider, which becomes a field when it is pressed
kit-slider-type = Type a value for { $name }
# Opens the dialog of the system for a file or a folder
kit-path-choose = Choose
kit-path-open = Show in the file manager
kit-path-missing = Not found: { $path }
kit-list-remove = Remove { $name }
# How many entries of a menu have a check mark
kit-ticked = { $count } of { $total }
kit-search-clear = Clear
# The field at the top of a long menu
kit-filter = Filter
kit-filter-nothing = Nothing matches "{ $text }"
# The box that waits for a key
kit-capture-press = Press a key
kit-capture-empty = No key yet

# Names of keys, where they differ from those in the key file
kit-key-numpad = Num { $digit }
kit-key-pageup = Page Up
kit-key-pagedown = Page Down
kit-key-printscreen = Print Screen
kit-key-mouse1 = Left button
kit-key-mouse2 = Right button
kit-key-mouse3 = Middle button
kit-key-mouse4 = Mouse 4
kit-key-mouse5 = Mouse 5
kit-key-doubleclick = Double click
kit-key-wheelup = Wheel up
kit-key-wheeldown = Wheel down
kit-key-wheelleft = Wheel left
kit-key-wheelright = Wheel right
kit-key-mediaplaypause = Play or pause
kit-key-mediaplay = Play
kit-key-mediapause = Pause
kit-key-mediastop = Stop
kit-key-mediatracknext = Next track
kit-key-mediatrackprevious = Previous track
kit-key-browserback = Browser back
kit-key-browserforward = Browser forward
