#!/usr/bin/perl
# Writes the .DS_Store that lays out the disk image's window as the old app's was: 540 by 380,
# icons of 80 points, the app on the left and Applications on the right.
# Usage: layout.pl <mounted volume> <app name> <volume title>
use strict;
use warnings;
use Encode qw(decode encode);

my ($volume, $app, $title) = @ARGV;
my $picture = '.background.tiff';
my @file = stat "$volume/$picture" or die "Missing $picture\n";

sub utf16 { encode('UTF-16BE', decode('UTF-8', $_[0])) }
sub hfs_time { $_[0] + 2_082_844_800 }    # seconds since 1904
sub tag {
    my ($id, $data) = @_;
    return pack('n n', $id, length $data) . $data . (length($data) % 2 ? "\0" : '');
}
sub counted { pack('n', length($_[0]) / 2) . $_[0] }

# The classic alias Finder keeps to its background picture. Its short fields are cut to size;
# the tags after them hold the names in full.
sub born {
    open my $stat, '-|', '/usr/bin/stat', '-f', '%B', $_[0] or die $!;
    my $at = <$stat>;
    close $stat or die "Cannot read creation time of $_[0]\n";
    return $at;
}
my $alias = pack('n n C a27 N a2 n N C a63 N N a4 a4 n n N a2 a10',
    2, 0, length($title) > 27 ? 27 : length $title, $title, hfs_time(born($volume)), 'H+', 0, 2, length $picture, $picture,
    $file[1], hfs_time(born("$volume/$picture")), '', '', 0xffff, 0xffff, 0, '', '')
    . tag(0, $title)
    . tag(2, "$title:$picture")
    . tag(14, counted(utf16($picture)))
    . tag(15, counted(utf16($title)))
    . tag(18, "/$picture")
    . tag(19, "/Volumes/$title")
    . pack('n n', 0xffff, 0);
$alias = pack('a4 n', '', 6 + length $alias) . $alias;

# A binary property list of one dictionary: enough for the two Finder reads.
sub plist {
    my @objects;
    my $add;
    $add = sub {
        my ($value) = @_;
        my $at = @objects;
        push @objects, undef;
        my $size = sub {
            my ($kind, $n) = @_;
            return chr($kind | $n) if $n < 15;
            return chr($kind | 15) . "\x11" . pack('n', $n);
        };
        if (ref $value eq 'ARRAY') {    # [type, value]
            my ($type, $v) = @$value;
            if    ($type eq 'bool')   { $objects[$at] = $v ? "\x09" : "\x08" }
            elsif ($type eq 'int')    { $objects[$at] = "\x11" . pack('n', $v) }
            elsif ($type eq 'real')   { $objects[$at] = "\x23" . pack('d>', $v) }
            elsif ($type eq 'data')   { $objects[$at] = $size->(0x40, length $v) . $v }
            else                      { $objects[$at] = $size->(0x50, length $v) . $v }
        } else {
            my @keys = sort keys %$value;
            my @refs = map { $add->([ 'string', $_ ]) } @keys;
            push @refs, map { $add->($value->{$_}) } @keys;
            $objects[$at] = $size->(0xd0, scalar @keys) . pack('C*', @refs);
        }
        return $at;
    };
    $add->($_[0]);
    my $out = 'bplist00';
    my @offsets;
    for (@objects) { push @offsets, length $out; $out .= $_ }
    my $table = length $out;
    $out .= pack('n*', @offsets);
    return $out . pack('x6 C C Q> Q> Q>', 2, 1, scalar @objects, 0, $table);
}

my $window = plist({
    (map { $_ => [ 'bool', 0 ] } qw(ContainerShowSidebar PreviewPaneVisibility ShowPathbar
        ShowSidebar ShowStatusBar ShowTabView ShowToolbar)),
    SidebarWidth => [ 'int', 180 ],
    WindowBounds => [ 'string', '{{400, 530}, {540, 380}}' ],
});
my $icons = plist({
    arrangeBy => [ 'string', 'none' ],
    (map { $_ => [ 'real', 1 ] } qw(backgroundColorBlue backgroundColorGreen backgroundColorRed)),
    backgroundImageAlias => [ 'data', $alias ],
    backgroundType => [ 'int', 2 ],
    (map { $_ => [ 'real', 0 ] } qw(gridOffsetX gridOffsetY scrollPositionX scrollPositionY)),
    gridSpacing => [ 'real', 100 ],
    iconSize => [ 'real', 80 ],
    labelOnBottom => [ 'bool', 1 ],
    showIconPreview => [ 'bool', 0 ],
    showItemInfo => [ 'bool', 0 ],
    textSize => [ 'real', 12 ],
    viewOptionsVersion => [ 'int', 1 ],
});

sub record {
    my ($name, $id, $type, $data) = @_;
    my $wide = utf16($name);
    $data = pack('N', length $data) . $data if $type eq 'blob';
    return pack('N', length($wide) / 2) . $wide . $id . $type . $data;
}
sub place { record($_[0], 'Iloc', 'blob', pack('N N n n n n', $_[1], 220, 0xffff, 0xffff, 0xffff, 0)) }

# Finder wants the records in the order of their names, without regard to case.
my @records = (
    record('.', 'bwsp', 'blob', $window),
    record('.', 'icvl', 'type', 'icnv'),
    record('.', 'icvp', 'blob', $icons),
    record('.', 'vSrn', 'long', pack('N', 1)),
);
my %places = ($app => 130, 'Applications' => 410);
push @records, map { place($_, $places{$_}) } sort { lc $a cmp lc $b } keys %places;

# The file is a buddy allocator of three blocks: its own table at 0x800, the tree's head at 0x20
# and the one leaf at 0x1000. An address is the offset with the size's power of two in it.
my $node = pack('N N', 0, scalar @records) . join('', @records);
die "Layout does not fit one block\n" if length $node > 0x1000;
my %free = map { $_ => [ 1 << $_ ] } 6 .. 10, 13 .. 30;
my $table = pack('N N N*', 3, 0, 0x800 | 11, 0x20 | 5, 0x1000 | 12, (0) x 253)
    . pack('N C a4 N', 1, 4, 'DSDB', 1)
    . join('', map { pack('N N*', scalar @{ $free{$_} || [] }, @{ $free{$_} || [] }) } 0 .. 31);
my $file = "\0" x 0x2004;
substr($file, 0, 36) = pack('N a4 N N N x16', 1, 'Bud1', 0x800, 0x800, 0x800);
substr($file, 0x24, 20) = pack('N5', 2, 0, scalar @records, 1, 0x1000);
substr($file, 0x804, length $table) = $table;
substr($file, 0x1004, length $node) = $node;
binmode STDOUT;
print $file;
