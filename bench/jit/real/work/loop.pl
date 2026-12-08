my $n = $ARGV[0]; my ($acc, @parts) = (0);
for my $i (1 .. $n) { $acc = ($acc * 31 + $i % 977) % 1000000007; push @parts, sprintf("%x", $acc) if $i % 7 == 0; }
my $s = join(",", @parts); my $cnt = () = $s =~ /[0-9a-f]*ab[0-9a-f]*/g; my %d; $d{substr($_, 0, 3)}++ for @parts;
print "$acc ", length($s), " $cnt ", scalar(keys %d), "\n";
