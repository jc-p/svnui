class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.9.3/svnui-0.9.3-x86_64-apple-darwin.tar.gz"
  sha256 "b054eee3abac2777cff52dcb206f81355facc55c03345c89759f431a7636e38f"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.9.3/svnui-0.9.3-aarch64-apple-darwin.tar.gz"
      sha256 "477a40b26af8d9baf903bd0d1b04d38d9c55c9104036aba5fd476947e5730dec"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.9.3", shell_output("#{bin}/svnui --version")
  end
end
