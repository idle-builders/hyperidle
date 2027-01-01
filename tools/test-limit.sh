#!/bin/sh
# Cargo puts test binaries in deps/ or build/<package>/<hash>/out/. Benches
# share those paths but Cargo passes --bench. Run programs and examples directly.
# check.sh and db-tests.sh build the whole workspace, so that nothing is compiled again for a
# selection, and name in HYPERIDLE_TEST_PACKAGES the packages whose tests are to run.
if [ -n "${HYPERIDLE_TEST_PACKAGES-}" ]; then
	case " $HYPERIDLE_TEST_PACKAGES " in *" $CARGO_PKG_NAME "*) ;; *) exit 0 ;; esac
fi
exec perl -e '
    use strict;
    my $binary = $ARGV[0];
    if ($binary !~ m{/(?:deps|build/[^/]+/[0-9a-f]+/out)/[^/]+-[0-9a-f]{16}$} || grep { $_ eq "--bench" } @ARGV) {
        exec {$binary} @ARGV or die "$binary: $!";
    }
    use Cwd "abs_path";
    use File::Find;
    use File::Path "remove_tree";
    use File::Temp "tempdir";
    my $timed_out;
    my $limit = $ENV{HYPERIDLE_TEST_LIMIT} || 900;
    # Short: a Unix socket path inside it has at most 104 bytes.
    my $folder = tempdir("hit.XXXXXX", DIR => "/tmp");
    my $inode = (stat $folder)[1];
    my $test = fork // die "fork: $!";
    if (!$test) {
        setpgrp or die "setpgrp: $!";
        $ENV{TMPDIR} = $folder;
        my $own = $binary;
        # A rebuild makes macOS distrust a running test and prompt for Keychain access.
        # Keep a link for the test PID, which can outlive this wrapper.
        if ($^O eq "darwin") {
            $own = "$binary.$$";
            for my $old (glob "\Q$binary\E.*") {
                next unless $old =~ /\A\Q$binary\E\.([1-9][0-9]*)\z/;
                unlink $old if $old eq $own || (!kill(0, $1) && $!{ESRCH});
            }
            link $binary, $own or die "$own: $!";
        }
        exec {$own} @ARGV or die "$own: $!";
    }
    # Give the group time to shut down its services even after Ctrl-C.
    for my $signal (qw(INT TERM HUP)) {
        $SIG{$signal} = sub { kill $signal, -$test; alarm 10 };
    }
    $SIG{ALRM} = sub {
        print STDERR "test-limit: $ARGV[0] timed out (limit $limit s). Rerun with --test-threads=1 to see the stuck test.\n";
        kill "TERM", -$test;
        sleep 5;
        kill "KILL", -$test;
        $timed_out = 1;
    };
    alarm $limit;
    1 until waitpid($test, 0) == $test;
    my $status = $?;
    alarm 0;
    kill "TERM", -$test;
    unlink "$binary.$test" if $^O eq "darwin";
    die "test directory replaced" unless (lstat $folder)[1] == $inode;
    # The Mac launcher detaches its host. Let the holder of this profile lock
    # close its own services before looking for a stranded database.
    find(sub {
        return unless $_ eq "host.lock" && -f $_ && (lstat $_)[3] == 1 && !-l $_;
        for (`/usr/sbin/lsof -a -c hyperidle-host -Fp host.lock`) {
            next unless /^p(\d+)$/;
            my $pid = $1;
            kill "TERM", $pid;
            for (1 .. 300) { last unless kill 0, $pid; select undef, undef, undef, 0.1 }
            die "host still running" if kill 0, $pid;
        }
    }, $folder) if $^O eq "darwin";
    # A database runs in its own group. Check the actual postgres working
    # directory before each signal: a stale pid may now belong to anyone.
    find(sub {
        return unless $_ eq "postmaster.pid" && !-l $_ && -f $_ && open my $file, "<", $_;
        my ($pid, $data, undef, undef, $socket) = map { scalar <$file> } 1..5;
        return unless defined $socket;
        chomp($pid, $data, $socket);
        return unless $pid =~ /^[1-9]\d{0,9}$/ && $pid > 1 && $pid <= 2147483647 && abs_path($data) eq abs_path(".");
        my $cwd = abs_path(".");
        my $owns = sub {
            if ($^O eq "linux") {
                return readlink("/proc/$pid/cwd") eq $cwd && readlink("/proc/$pid/exe") =~ m{/postgres$};
            }
            return grep { $_ eq "n$cwd\n" } `/usr/sbin/lsof -a -p $pid -d cwd -c postgres -Fn`;
        };
        return unless $owns->();
        for my $stop (qw(INT QUIT)) {
            last unless -f "postmaster.pid" && $owns->();
            kill $stop, $pid;
            for (1 .. 300) { last unless kill 0, $pid; select undef, undef, undef, 0.1 }
        }
        die "postgres still running in $cwd" if $owns->();
        rmdir $socket if $socket =~ m{^/tmp/hi-pg-\w+$};
    }, $folder);
    remove_tree($folder) if (lstat $folder)[1] == $inode;
    exit($timed_out ? 124 : $status & 127 ? 128 + ($status & 127) : $status >> 8);
' "$@"
