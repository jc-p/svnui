class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.9.1/svnui-0.9.1-x86_64-apple-darwin.tar.gz"
  sha256 "6d4f8e193042148db27a57b4ff9090c3772c11b77e053ff0317aa4c7c2ac4067"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.9.1/svnui-0.9.1-aarch64-apple-darwin.tar.gz"
      sha256 "a4b8da26d36dbc4330b800a6de9952ed1b8a641acc3b0fad88ee5ff96edc6e99"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.9.1", shell_output("#{bin}/svnui --version")
  end
end
