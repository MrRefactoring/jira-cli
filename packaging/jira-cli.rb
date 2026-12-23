class JiraCli < Formula
  desc "Jira Cloud and Data Center from the terminal"
  homepage "https://github.com/MrRefactoring/jira-cli"
  license "MIT"
  head "https://github.com/MrRefactoring/jira-cli.git", branch: "master"

  depends_on "rust" => :build

  def install
    system "cargo", "build", "--release", "--locked", "--bins", "--package", "jira-rs-cli"
    bin.install "target/release/jira", "target/release/jrs"
    man1.install "docs/man/jira.1"
    (share/"jira-rs-cli").mkpath
    (share/"jira-rs-cli/brew").write version.to_s
    return if ENV["JIRA_NO_COMPLETION"] == "1"

    %w[jira jrs].each do |name|
      {
        "bash"       => bash_completion/name,
        "zsh"        => zsh_completion/"_#{name}",
        "fish"       => fish_completion/"#{name}.fish",
        "powershell" => pwsh_completion/"_#{name}.ps1",
      }.each do |shell, path|
        path.dirname.mkpath
        path.write Utils.safe_popen_read(bin/name, "completion", shell, "--dynamic")
      end
    end
  end

  test do
    assert_match "operations", shell_output("#{bin}/jira version")
    assert_match "jrs", shell_output("#{bin}/jrs completion zsh --dynamic")
  end
end
