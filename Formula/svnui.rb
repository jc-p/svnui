class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.5/svnui-1.0.5-x86_64-apple-darwin.tar.gz"
  sha256 "a1f856bc49a610bcc16a80a8c5034ab35f351c5082356c2a51c912f185dfb72e"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.5/svnui-1.0.5-aarch64-apple-darwin.tar.gz"
      sha256 "565fa6a51182c24da88cac5bc35c8b6611c077abfcc66223b9217d38b23cda16"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.5", shell_output("#{bin}/svnui --version")
  end
end
