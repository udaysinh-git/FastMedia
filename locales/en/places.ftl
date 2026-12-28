# Folders, places, connections
cmd-places-add = Add connection
cmd-places-open = Open a place
cmd-places-edit = Edit connection
cmd-places-remove = Remove
cmd-places-disconnect = Disconnect
cmd-places-move_up = Move up
cmd-places-move_down = Move down
cmd-places-sign-in = Sign in to this server
cmd-places-retry = Connect again
cmd-places-search = Search all servers
cmd-places-go = Go to a folder
cmd-places-pin = Pin to the sidebar
cmd-places-unpin = Unpin

# Sidebar
places-title = Places
places-connections = Connections
places-found = Found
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
places-untrusted = Identity not approved

# Status bar
places-status-connecting = Connecting to { $name }
places-status-connected = { $name }: connected
places-status-plain = { $name }: connected, not encrypted
places-error-said = The server says: { $text }
places-status-offline = { $name }: offline
places-status-again = { $name }: offline, trying again in { $seconds } s
places-status-asking = { $name }: offline, trying again
places-checked-now = Checked just now
places-checked-minutes = Checked { $count } min ago
places-checked-hours = Checked { $count } h ago
places-checked-days =
    { $count ->
        [one] Checked { $count } day ago
       *[other] Checked { $count } days ago
    }
places-status-login = { $name }: sign in needed
places-status-trust = { $name }: identity not approved

# The dialog that adds or changes a server
places-add-title = Add a connection
places-edit-title = Edit { $name }
places-type = Type
places-copyparty = copyparty
places-sftp = SFTP
places-smb = SMB (Windows share)
places-s3 = S3 (MinIO and others)
places-ftp = FTP
places-rclone = rclone (its own list of services)
places-rclone-remote = Remote
places-rclone-hint = All of them
places-rclone-password = Password of the rclone configuration
places-tls = Use TLS (FTPS)
places-r2 = Cloudflare R2
places-aws = Amazon S3
places-b2 = Backblaze B2
places-wasabi = Wasabi
places-bucket = Bucket and folder
places-bucket-hint = photos/2024, or empty for all buckets
places-access-key = Access key
places-secret-key = Secret key
places-region = Region
places-account = Account ID
places-bucket-host = The bucket is a part of the host name
places-needs-option = This is a part of the address of the service.
places-webdav = WebDAV
places-name = Name
places-host = Host
places-port = Port
places-https = Use HTTPS
places-read-only = Read only: change nothing on the server
places-keep-nothing = Keep no files of this server on this computer
places-no-https = Not encrypted. Others in the same network can read the password and the files.
places-public-no-https = Not encrypted, and the way to this server goes over the internet. Everybody on that way can read the password and the files. Use HTTPS if the server has it.
places-folder = Folder
places-share = Share and folder
places-share-hint = photos/2024, or empty for all shares
places-domain = Domain
places-folder-choose = Choose on the server
places-folder-up = Up
places-folder-take = Use this folder
places-folder-back = Back
places-folder-none = No folders in here.
places-kept-in = Saved passwords are kept in { $store }.
places-store-windows = the Windows Credential Manager
places-store-macos = your keychain
places-store-linux = the key store of your desktop. Without one they are kept until FastMedia closes
places-user = User
places-optional = Optional
places-password = Password
places-passphrase = Password or key passphrase
places-unchanged = Unchanged
places-key-file = Private key file
places-key-choose = Choose a file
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
places-wrong-host = This is not the name of a server. Paste the address from your browser, or type a name such as nas.local.
places-wrong-address-port = The port after the colon must be a number from 1 to 65535.
places-wrong-protocol = FastMedia can open copyparty (http, https), WebDAV (webdav, webdavs), SFTP, SMB, FTP (ftp, ftps) and S3 (s3, s3s) addresses.
places-known-host = This server is already in the list.
places-wrong-port = Enter a number from 1 to 65535.
places-needs-user = Enter the name of your account.

# Removing
places-remove-title = Remove { $name }?
places-remove-text = FastMedia forgets the connection and its password. The files stay on the server.

places-remove-files = Also delete { $size } of its files that are kept on this computer

# Signing in
places-login-title = Sign in to { $name }
places-login-text = The server asks for a password or has refused the last one.
places-sign-in = Sign in
places-remember = Remember the password

# Host keys and certificates
places-certificate-text = The server shows a certificate that this computer does not know. A server at home often has one like that. Compare the fingerprint with the one on the server. FastMedia then accepts only this certificate.
places-certificate-changed-title = The certificate of { $host } has changed
places-certificate-subject = Made for: { $name }
places-certificate-issuer = Made by: { $name }
places-certificate-hosts = Addresses: { $names }
places-certificate-valid = Valid from { $from } to { $until }
places-certificate-outdated = Not valid today, only from { $from } to { $until }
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
places-error-trust = The identity of the server was not approved.
places-error-changed = The identity of the server has changed.
places-error-offline = The server can't be reached.
places-error-time = The server took too long to answer.
places-error-lost = The connection to the server was lost.
places-error-folder = This folder is not on the server.
places-error-permission = Your account may not open this folder.
places-error-unsupported = This build of FastMedia can't open such a server.
places-error-protocol = The answer of the server makes no sense.
places-error-busy = The server is busy.
places-error-server = The server has reported an error of its own (HTTP { $status }).
places-error-address = This is not an address that FastMedia can open.
places-error-cancelled = The request was cancelled.
places-error-other = The server could not do this.
places-error-name = No computer with this name was found.
places-error-refused = The computer is there, but nothing answers on this port.
places-error-no-answer = Nothing answers at this address.
places-error-needs-https = This server wants HTTPS.
places-error-no-https = This server does not use HTTPS on this port.
places-error-tls = No secure connection to the server was possible.
places-error-certificate = The certificate of the server is not trusted.
places-error-not-http = Something other than a web server answers on this port.
places-error-not-webdav = A web server answers, but there is no WebDAV at this address.
places-error-not-copyparty = A web server answers, but it is not copyparty.
places-error-not-ssh = No SFTP server answers on this port.
places-error-not-smb = No server for Windows shares answers on this port.
places-error-archive = This archive is damaged or of a kind that FastMedia cannot read.
places-error-no-rclone = The program rclone was not found or does not start.
places-error-not-ftp = No FTP server answers on this port.
places-error-no-ftps = This server has no FTPS.
places-error-not-s3 = A server answers, but it does not speak S3.
places-error-access-key = The service does not know this access key.
places-error-secret-key = The secret key does not belong to this access key.
places-error-region = The bucket is in another region.
places-error-clock = The clock of this computer is wrong, so the service refuses every request.
places-error-no-bucket = There is no bucket with this name.
places-error-bucket-needed = This key may not see the list of buckets.
places-error-elsewhere = The server sends FastMedia on to { $host }.
places-error-banned = The server has blocked this computer for a while, usually after several wrong passwords.
places-error-nothing = The login works, but this account may not read anything here.
places-error-key-file = The private key file was not found.
places-error-list = The list of saved servers can't be read.

# What to try then
places-try-name = Check the spelling, or enter the IP address of the server instead.
places-try-refused = Check the port, and that the server program is running.
places-try-offline = Check the address and the network, and that a firewall does not block the port.
places-try-https = Turn on "Use HTTPS" for this connection. The port is { $port }.
places-try-no-https = Turn off "Use HTTPS", or enter the port that the server uses for HTTPS.
places-try-tls = Check the port and the HTTPS settings of the server.
places-try-trust = Connect again to see its fingerprint and to approve it.
places-try-changed = Ask the owner of the server whether it was set up again. Connect again to compare the fingerprints.
places-try-not-webdav = Look in the settings of the server for the address of its WebDAV. For Nextcloud, enter your user name and leave the folder empty.
places-try-not-copyparty = Check the port. copyparty usually uses 3923, and SFTP uses 22.
places-try-not-ssh = Check the type and the port. SFTP usually uses 22, and copyparty uses 3923.
places-try-not-smb = Check the port, which is usually 445. Very old devices that only know SMB 1 cannot be opened.
places-try-archive = Copy it to this computer and open it with another program.
places-try-no-rclone = Install it from rclone.org, or name it in the settings under Servers.
places-try-not-ftp = Check the type and the port. FTP usually uses 21. For a server that only knows FTPS on port 990, turn on "Use TLS".
places-try-no-ftps = Turn off "Use TLS" if you trust the network. Others in it can then read the password and the files.
places-try-not-s3 = Check the address and the port. The web page for the settings of a server often has another port than its S3 service.
places-try-access-key = Copy the access key again. For Cloudflare R2, check the account ID as well.
places-try-secret-key = Copy the secret key again. If it is lost, make a new pair of keys at the service.
places-try-region = Look up the region of the bucket at the service and enter it.
places-try-clock = Set the date and the time of this computer, then try again.
places-try-no-bucket = Check the name of the bucket. It can also belong to another account.
places-try-bucket-needed = Enter the name of the bucket in the connection.
places-try-elsewhere = A proxy with its own login page may stand in front of it. Enter the address of copyparty itself.
places-try-banned = Ask the owner of the server to lift the block, or wait. copyparty blocks for a day unless it is set up differently.
places-try-nothing = Enter the folder that you may read as the folder of this connection.
places-try-key-file = Check the path of the key file.
places-try-list = Look for a mistake in the file connections.toml beside the settings.
places-try-password = Type the password again. After several wrong ones the server may block this computer.
places-try-again = Try again in a moment.
places-try-folder = Check the folder. The names on a server can differ in upper and lower case.
places-try-permission = Sign in with another account, or ask the owner of the server for access.
places-try-protocol = Check the type and the port.
places-try-server = Try again. If it stays like this, the log of the server says more.
places-try-address = An address looks like copyparty://nas.local/photos or sftp://user@nas.local/photos.

# While a picture or video comes from a server
places-fetched = { $done } of { $total }, { $speed }/s
