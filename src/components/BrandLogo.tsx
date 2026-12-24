interface BrandLogoProps {
  size?: number;
  className?: string;
}

export function BrandLogo({ size = 18, className = "" }: BrandLogoProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={`shrink-0 ${className}`}
      aria-hidden="true"
    >
      <rect
        x="1"
        y="1"
        width="22"
        height="22"
        rx="3.5"
        fill="rgb(var(--studio-strip))"
        stroke="rgb(var(--studio-control))"
        strokeWidth="1.2"
      />
      {/* Left accent fader */}
      <rect x="5.2" y="4.5" width="2.2" height="15" rx="0.8" fill="rgb(var(--studio-track))" />
      <rect x="5.2" y="10.2" width="2.2" height="9.3" rx="0.8" fill="rgb(var(--studio-accent))" />
      <rect x="4" y="8.8" width="4.6" height="2.4" rx="0.6" fill="rgb(var(--studio-thumb))" />
      {/* Center segmented meter */}
      <rect x="10.8" y="4.5" width="2.4" height="15" rx="0.8" fill="rgb(var(--studio-track))" />
      <rect x="10.8" y="16.5" width="2.4" height="2.6" rx="0.4" fill="rgb(var(--meter-green))" />
      <rect x="10.8" y="13" width="2.4" height="2.6" rx="0.4" fill="rgb(var(--meter-green))" />
      <rect x="10.8" y="9.5" width="2.4" height="2.6" rx="0.4" fill="rgb(var(--meter-yellow))" />
      <rect x="9.7" y="5.8" width="4.6" height="2.4" rx="0.6" fill="rgb(var(--studio-accent))" />
      {/* Right accent fader */}
      <rect x="16.6" y="4.5" width="2.2" height="15" rx="0.8" fill="rgb(var(--studio-track))" />
      <rect x="16.6" y="13.2" width="2.2" height="6.3" rx="0.8" fill="rgb(var(--studio-accent))" />
      <rect x="15.4" y="11.8" width="4.6" height="2.4" rx="0.6" fill="rgb(var(--studio-thumb))" />
    </svg>
  );
}
