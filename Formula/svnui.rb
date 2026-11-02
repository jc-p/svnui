class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.8.0/svnui-0.8.0-x86_64-apple-darwin.tar.gz"
  sha256 "9e177cd4e1a1b63e39c44f5bd156cb77d937566942ca5b6bacfd459bfb4358bd"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.8.0/svnui-0.8.0-aarch64-apple-darwin.tar.gz"
      sha256 "443f83d55f0ed707681cc8792a2a269bb979f3db045de45a22404fda1c1fbf43"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.8.0", shell_output("#{bin}/svnui --version")
  end
end
