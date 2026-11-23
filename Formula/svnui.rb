class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.3/svnui-1.0.3-x86_64-apple-darwin.tar.gz"
  sha256 "f0f004b5aeefcdc57266dc994b017c6adccf0d128062587b2def0cfba3db876e"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.3/svnui-1.0.3-aarch64-apple-darwin.tar.gz"
      sha256 "97a785ca6581b0cf83253b4b0b6aec4201fcc6b2439473d966636010f2c320c6"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.3", shell_output("#{bin}/svnui --version")
  end
end
