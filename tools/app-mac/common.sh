# What the Mac scripts share. Sourced from the repository root.
# The released app's name and id. They change here when it takes the old app's place;
# the launcher reads the name from this file too.
name='HyperIdle Native'
id=com.hyperidle.native

# The one version of the app, from the Cargo workspace.
app_version(){ sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml; }
