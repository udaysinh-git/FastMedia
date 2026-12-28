# Folders, places, connections
cmd-places-add = Add connection
cmd-places-open = Open a place
cmd-places-edit = Edit connection
cmd-places-remove = Remove
cmd-places-disconnect = Disconnect
cmd-places-sign-in = Sign in to this server
cmd-places-retry = Connect again
cmd-places-go = Go to a folder
cmd-places-pin = Pin to the sidebar
cmd-places-unpin = Unpin

# Sidebar
places-title = Places
places-connections = Connections
places-home = Home
places-pictures = Pictures
places-videos = Videos
places-music = Music
places-downloads = Downloads
places-desktop = Desktop
places-computer = Computer
places-open = Open
places-connecting = Connecting
places-connected = Connected
places-offline = Offline
places-needs-login = Sign in needed
places-untrusted = Host key not approved

# Status bar
places-status-connecting = Connecting to { $name }
places-status-connected = { $name }: connected
places-status-offline = { $name }: offline
places-status-login = { $name }: sign in needed
places-status-trust = { $name }: host key not approved

# The dialog that adds or changes a server
places-add-title = Add a connection
places-edit-title = Edit { $name }
places-type = Type
places-copyparty = copyparty
places-sftp = SFTP
places-name = Name
places-host = Host
places-port = Port
places-https = Use HTTPS
places-no-https = Others in the same network can read the password.
places-folder = Folder
places-user = User
places-optional = Optional
places-password = Password
places-passphrase = Password or key passphrase
places-unchanged = Unchanged
places-key-file = Private key file
places-key-usual = The usual keys in ~/.ssh
places-test = Test connection
places-testing = Connecting to the server
places-works = The connection works.
places-save = Save
places-saving = Saving
places-cancel = Cancel
places-remove = Remove
places-not-saved = The connection was not saved. { $reason }
places-key-store = The password is kept until FastMedia closes, because the key store of the system is not available
places-needs-host = Enter the name or address of the server.
places-wrong-host = This is no name of a server.
places-known-host = This server is already in the list.
places-wrong-port = Enter a number from 1 to 65535.
places-needs-user = Enter the name of your account.

# Removing
places-remove-title = Remove { $name }?
places-remove-text = FastMedia forgets the connection and its password. The files stay on the server.

# Signing in
places-login-title = Sign in to { $name }
places-login-text = The server asks for a password or has refused the last one.
places-sign-in = Sign in
places-remember = Remember the password

# Host keys
places-trust-title = Connect to { $host } for the first time?
places-trust-changed-title = The host key of { $host } has changed
places-trust-text = Compare this fingerprint with the one that the owner of the server gives you.
places-trust-changed = The server may have been set up again, or another computer answers in its place. Ask the owner before you go on.
places-trust-kind = Key type: { $kind }
places-trust-previous = Approved before: { $key }
places-trust-once = Trust once
places-trust-remember = Trust and remember

# What went wrong with a server
places-error-login = The server asks for a password.
places-error-password = The server has refused the user or the password.
places-error-trust = The host key of the server was not approved.
places-error-changed = The host key of the server has changed.
places-error-offline = The server can't be reached.
places-error-time = The server took too long to answer.
places-error-lost = The connection to the server was lost.
places-error-folder = This folder is not on the server.
places-error-permission = Your account may not open this folder.
places-error-unsupported = This build of FastMedia can't open such a server.
places-error-protocol = The answer of the server makes no sense. Check the type and the port.
places-error-other = The server reports an error ({ $reason }).

# While a picture or video comes from a server
places-fetched = { $done } of { $total }, { $speed }/s
