#!/usr/bin/env bash
# After an update needrestart must leave Obuntu's one-off jobs alone, and still restart the services that stay up.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v perl >/dev/null || { echo "perl not installed: skipped"; exit 0; }
perl -we '
  our %nrconf = (override_rc => {});
  open my $f, "<", $ARGV[0] or die; local $/; my $t = <$f>; eval $t; die $@ if $@;
  my $kept = sub { my $u = shift; for (sort keys %{$nrconf{override_rc}}) { return !$nrconf{override_rc}{$_} if $u =~ /$_/ } 0 };
  my $bad = 0;
  for (qw(obuntu-malware-scan obuntu-malware-rootkit obuntu-malware-update obuntu-trivy-daily obuntu-trivy-boot obuntu-instant-update)) { $kept->("$_.service") or do { print "restarted: $_\n"; $bad = 1 } }
  for (qw(obuntu-malware-onaccess obuntu-broker ssh)) { $kept->("$_.service") and do { print "left alone: $_\n"; $bad = 1 } }
  exit $bad' overlay/etc/needrestart/conf.d/60-obuntu.conf
grep -q '"etc/needrestart/conf.d/60-obuntu.conf"' scripts/build-obuntu-debs.sh || { echo "not packaged"; exit 1; }
echo "needrestart leaves scans alone: ok"
